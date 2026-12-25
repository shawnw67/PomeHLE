/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Audio file decoding and OpenAL bindings.
//!
//! The audio file decoding support is an abstraction over various libraries
//! (currently [hound] and [symphonia]), usage of which should be
//! confined to this module.
//!
//! Resources:
//! - [Apple Core Audio Format Specification 1.0](https://developer.apple.com/library/archive/documentation/MusicAudio/Reference/CAFSpec/CAF_intro/CAF_intro.html)

mod ima4;
pub mod mic;
pub mod openal;
pub mod symphonia_formats;

pub use ima4::decode_ima4;
pub use symphonia_formats::FrameDecoder;

/// Decode the audio track of a file (e.g. the AAC track of an MPEG-4 movie)
/// to 16-bit little-endian interleaved PCM. Returns the samples, the sample
/// rate and the channel count.
pub fn decode_audio_track_to_pcm(bytes: Vec<u8>) -> Option<(Vec<u8>, u32, u32)> {
    let pcm = symphonia_formats::decode_symphonia_to_pcm(Cursor::new(bytes)).ok()?;
    Some((pcm.bytes, pcm.sample_rate, pcm.channels))
}

use crate::fs::{Fs, GuestPath};
use std::io::Cursor;

#[derive(Debug)]
pub enum AudioFileOpenError {
    FileReadError,
    FileDecodeError,
}

#[derive(Debug)]
pub enum AudioFormat {
    LinearPcm {
        is_float: bool,
        is_little_endian: bool,
    },
    MpegLayer3,
    Mpeg4Aac,
}
/// Fields have the same meanings as in the Core Audio Format's
/// Audio Description chunk, which is in turn similar to Core Audio Types'
/// `AudioStreamBasicDescription`.
#[derive(Debug)]
pub struct AudioDescription {
    /// Hz
    pub sample_rate: f64,
    pub format: AudioFormat,
    pub bytes_per_packet: u32,
    pub frames_per_packet: u32,
    pub channels_per_frame: u32,
    pub bits_per_channel: u32,
}

pub struct AudioFile(AudioFileInner, Vec<(u32, Vec<u8>)>, AudioContainer);

/// The input container is independent of the decoded sample format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AudioContainer {
    Wave,
    Caf,
    Other,
}

/// Preserve CAF metadata verbatim. Chunk headers are big endian, but payloads
/// are opaque to AudioFileGetUserData (some games write little-endian markers).
fn caf_user_data(bytes: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let mut chunks = Vec::new();
    if bytes.get(..8) != Some(b"caff\0\x01\0\0") {
        return chunks;
    }
    let mut offset = 8;
    while let Some(header) = bytes.get(offset..).and_then(|b| b.get(..12)) {
        let id = u32::from_be_bytes(header[..4].try_into().unwrap());
        let size = i64::from_be_bytes(header[4..].try_into().unwrap());
        let Ok(size) = usize::try_from(size) else {
            break; // A final data chunk may extend to EOF (size -1).
        };
        let start = offset + 12;
        let Some(end) = start.checked_add(size) else {
            break;
        };
        let Some(data) = bytes.get(start..end) else {
            break;
        };
        // Audio data and padding aren't user metadata, and can be very large.
        if !matches!(&header[..4], b"data" | b"free") {
            chunks.push((id, data.to_vec()));
        }
        offset = end;
    }
    chunks
}
enum AudioFileInner {
    Wave(hound::WavReader<Cursor<Vec<u8>>>),
    Symphonia(symphonia_formats::SymphoniaDecodedToPcm),
    CompressedMp3(CompressedPackets),
    CompressedAac(CompressedPackets),
}

impl AudioFile {
    pub(crate) fn container(&self) -> AudioContainer {
        self.2
    }

    pub fn open_for_reading<P: AsRef<GuestPath>>(
        path: P,
        fs: &Fs,
    ) -> Result<Self, AudioFileOpenError> {
        Self::open_for_reading_impl(path, fs, false)
    }

    /// Like `open_for_reading`, but MPEG audio keeps its compressed frames
    /// instead of being decoded to PCM.
    ///
    /// Real Audio File Services serves compressed packets for compressed
    /// files, and apps that stream those packets into an `AudioQueue` (which
    /// decodes them on the device) depend on that: they size their reads by
    /// packets, so handing them PCM "packets" of one frame each makes their
    /// buffers and playback accounting collapse. Only apps known to need the
    /// raw frames should use this, because most of our guests still expect
    /// decoded PCM from `AudioFileReadBytes`/`AudioFileReadPackets`.
    pub fn open_for_reading_with_compressed_mp3<P: AsRef<GuestPath>>(
        path: P,
        fs: &Fs,
    ) -> Result<Self, AudioFileOpenError> {
        Self::open_for_reading_impl(path, fs, true)
    }

    fn open_for_reading_impl<P: AsRef<GuestPath>>(
        path: P,
        fs: &Fs,
        compressed_mp3: bool,
    ) -> Result<Self, AudioFileOpenError> {
        // TODO: it would be better not to load the whole file at once
        let Ok(bytes) = fs.read(path.as_ref()) else {
            // TODO: Handle other FS related errors?
            return Err(AudioFileOpenError::FileReadError);
        };

        let bytes = if compressed_mp3 {
            match Self::read_mp3_packets_from_vec(bytes) {
                Ok(file) => return Ok(file),
                Err(bytes) => bytes,
            }
        } else {
            bytes
        };

        if let Ok(audio_file) = Self::read_from_vec(bytes) {
            Ok(audio_file)
        } else {
            log!(
                "Could not decode audio file at path {:?}, likely an unimplemented file format.",
                path.as_ref()
            );
            Err(AudioFileOpenError::FileReadError)
        }
    }

    pub fn read_from_vec(bytes: Vec<u8>) -> Result<Self, AudioFileOpenError> {
        let user_data = caf_user_data(&bytes);
        // WavReader::new() consume the reader (in this case, a Cursor)
        // passed to it. This is a bit annoying considering we don't know
        // which is appropriate for the file. This is worked around here by
        // using temporary readers for checking if the file is the supported
        // format, then recreating the reader if that works.
        if let Ok(spec) = hound::WavReader::new(Cursor::new(&bytes)).map(|r| r.spec()) {
            let mut reader = hound::WavReader::new(Cursor::new(bytes)).unwrap();
            if matches!(spec.bits_per_sample, 8 | 16)
                && spec.sample_format == hound::SampleFormat::Int
            {
                return Ok(AudioFile(
                    AudioFileInner::Wave(reader),
                    user_data,
                    AudioContainer::Wave,
                ));
            }
            // Convert 24-bit/32-bit int and 32-bit float WAVs to 16-bit PCM.
            let pcm_bytes: Option<Vec<u8>> = match (spec.sample_format, spec.bits_per_sample) {
                (hound::SampleFormat::Int, 24) => reader
                    .samples::<i32>()
                    .map(|s| s.ok().map(|v| ((v >> 8) as i16).to_le_bytes()))
                    .collect::<Option<Vec<[u8; 2]>>>()
                    .map(|v| v.into_flattened()),
                (hound::SampleFormat::Int, 32) => reader
                    .samples::<i32>()
                    .map(|s| s.ok().map(|v| ((v >> 16) as i16).to_le_bytes()))
                    .collect::<Option<Vec<[u8; 2]>>>()
                    .map(|v| v.into_flattened()),
                (hound::SampleFormat::Float, 32) => reader
                    .samples::<f32>()
                    .map(|s| {
                        s.ok()
                            .map(|v| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
                    })
                    .collect::<Option<Vec<[u8; 2]>>>()
                    .map(|v| v.into_flattened()),
                _ => None,
            };
            if let Some(pcm_bytes) = pcm_bytes {
                return Ok(AudioFile(
                    AudioFileInner::Symphonia(symphonia_formats::SymphoniaDecodedToPcm {
                        bytes: pcm_bytes,
                        sample_rate: spec.sample_rate,
                        channels: u32::from(spec.channels),
                    }),
                    user_data,
                    AudioContainer::Wave,
                ));
            }
            return Err(AudioFileOpenError::FileDecodeError);
        }
        // TODO: Real MP3/MP4/Non-linear PCM container handling. Currently we
        // are immediately decoding the entire file to PCM and acting as if
        // it's a PCM file, simply because because this is easier. Full MP3
        // support would require a lot of changes in Audio Toolbox.
        if bytes.starts_with(b"caff") {
            match Self::read_aac_packets_from_vec(bytes) {
                Ok(file) => Ok(file),
                Err(bytes) => {
                    if let Ok(pcm) = symphonia_formats::decode_symphonia_to_pcm(Cursor::new(bytes))
                    {
                        Ok(AudioFile(
                            AudioFileInner::Symphonia(pcm),
                            user_data,
                            AudioContainer::Caf,
                        ))
                    } else {
                        Err(AudioFileOpenError::FileDecodeError)
                    }
                }
            }
        } else if let Some((
            sample_rate,
            channels_per_frame,
            frames_per_packet,
            packet_bytes,
            packet_offsets,
            magic_cookie,
        )) = symphonia_formats::extract_m4a_aac_packets(&bytes)
        {
            Ok(AudioFile(
                AudioFileInner::CompressedAac(CompressedPackets {
                    sample_rate,
                    channels_per_frame,
                    frames_per_packet,
                    packet_bytes,
                    packet_offsets,
                    magic_cookie,
                }),
                user_data,
                AudioContainer::Other,
            ))
        } else if let Ok(pcm) = symphonia_formats::decode_symphonia_to_pcm(Cursor::new(bytes)) {
            Ok(AudioFile(
                AudioFileInner::Symphonia(pcm),
                user_data,
                AudioContainer::Other,
            ))
        } else {
            Err(AudioFileOpenError::FileDecodeError)
        }
    }

    pub fn audio_description(&self) -> AudioDescription {
        match self.0 {
            AudioFileInner::Wave(ref wave_reader) => {
                let hound::WavSpec {
                    channels,
                    sample_rate,
                    bits_per_sample,
                    sample_format,
                } = wave_reader.spec();
                // Hound supports unsigned 8-bit, signed 16-bit, signed 24-bit
                // and floating-point 32-bit linear PCM. We should expose all of
                // these eventually, but we should only expose formats we've
                // tested.
                assert!(matches!(bits_per_sample, 8 | 16));
                assert!(sample_format == hound::SampleFormat::Int);

                AudioDescription {
                    sample_rate: sample_rate.into(),
                    format: AudioFormat::LinearPcm {
                        is_float: false,
                        is_little_endian: true,
                    },
                    bytes_per_packet: u32::from(channels * bits_per_sample / 8),
                    frames_per_packet: 1,
                    channels_per_frame: channels.into(),
                    bits_per_channel: bits_per_sample as u32,
                }
            }
            AudioFileInner::Symphonia(symphonia_formats::SymphoniaDecodedToPcm {
                sample_rate,
                channels,
                ..
            }) => AudioDescription {
                sample_rate: f64::from(sample_rate),
                format: AudioFormat::LinearPcm {
                    is_float: false,
                    is_little_endian: true,
                },
                bytes_per_packet: channels * 2,
                frames_per_packet: 1,
                channels_per_frame: channels,
                bits_per_channel: 16,
            },
            AudioFileInner::CompressedMp3(ref packets) => AudioDescription {
                sample_rate: packets.sample_rate,
                format: AudioFormat::MpegLayer3,
                bytes_per_packet: 0,
                frames_per_packet: packets.frames_per_packet,
                channels_per_frame: packets.channels_per_frame,
                bits_per_channel: 0,
            },
            AudioFileInner::CompressedAac(ref packets) => AudioDescription {
                sample_rate: packets.sample_rate,
                format: AudioFormat::Mpeg4Aac,
                bytes_per_packet: 0,
                frames_per_packet: packets.frames_per_packet,
                channels_per_frame: packets.channels_per_frame,
                bits_per_channel: 0,
            },
        }
    }

    pub fn user_data(&self, id: u32, index: u32) -> Option<&[u8]> {
        self.1
            .iter()
            .filter(|(chunk_id, _)| *chunk_id == id)
            .nth(index as usize)
            .map(|(_, data)| data.as_slice())
    }

    fn bytes_per_sample(&self) -> u64 {
        let AudioDescription {
            format,
            bytes_per_packet,
            frames_per_packet,
            channels_per_frame,
            ..
        } = self.audio_description();
        if !matches!(format, AudioFormat::LinearPcm { .. }) {
            panic!("{format:?} is a compressed format!");
        }
        ((bytes_per_packet / frames_per_packet) / channels_per_frame).into()
    }

    pub fn byte_count(&self) -> u64 {
        match self.0 {
            AudioFileInner::Wave(ref wave_reader) => {
                let sample_count = wave_reader.len(); // position-independent
                u64::from(sample_count) * self.bytes_per_sample()
            }
            AudioFileInner::Symphonia(symphonia_formats::SymphoniaDecodedToPcm {
                ref bytes,
                ..
            }) => bytes.len() as u64,
            AudioFileInner::CompressedMp3(ref packets) => packets.byte_count(),
            AudioFileInner::CompressedAac(ref packets) => packets.byte_count(),
        }
    }

    pub fn packet_count(&self) -> u64 {
        match self.0 {
            AudioFileInner::Wave(_)
            | AudioFileInner::Symphonia(symphonia_formats::SymphoniaDecodedToPcm { .. }) => {
                // never variable-size
                self.byte_count() / u64::from(self.packet_size_fixed())
            }
            AudioFileInner::CompressedMp3(ref packets) => packets.packet_count(),
            AudioFileInner::CompressedAac(ref packets) => packets.packet_count(),
        }
    }

    /// Returns the packet size if this audio format has a constant packet size,
    /// or 0 for variable-size compressed packets.
    pub fn packet_size_fixed(&self) -> u32 {
        self.audio_description().bytes_per_packet
    }

    pub fn packet_size_upper_bound(&self) -> u32 {
        match self.0 {
            AudioFileInner::CompressedMp3(ref packets) => packets.packet_size_upper_bound(),
            AudioFileInner::CompressedAac(ref packets) => packets.packet_size_upper_bound(),
            _ => self.packet_size_fixed(),
        }
    }

    /// Read `buffer.len()` bytes of audio data from byte offset `offset`.
    /// Returns the number of bytes read.
    pub fn read_bytes(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, ()> {
        match self.0 {
            AudioFileInner::Wave(_) => {
                let bytes_per_sample = self.bytes_per_sample();
                assert!(offset.is_multiple_of(bytes_per_sample));
                assert!(u64::try_from(buffer.len())
                    .unwrap()
                    .is_multiple_of(bytes_per_sample));

                let sample_count = u64::try_from(buffer.len()).unwrap() / bytes_per_sample;
                let sample_count: usize = sample_count.try_into().unwrap();

                let AudioFileInner::Wave(ref mut wave_reader) = self.0 else {
                    unreachable!()
                };

                let channels: u64 = wave_reader.spec().channels.into();
                // WavReader expects number of samples which are
                // independent of the number of channels here
                wave_reader
                    .seek((offset / (bytes_per_sample * channels)).try_into().unwrap())
                    .map_err(|_| ())?;

                let mut byte_offset = 0;
                for sample in wave_reader.samples().take(sample_count) {
                    let sample: i16 = sample.map_err(|_| ())?;
                    match bytes_per_sample {
                        // From the OpenAL docs: 8-bit PCM data is expressed as
                        // an unsigned value over the range 0 to 255, 128 being
                        // an audio output level of zero. Loaded wav samples
                        // must be converted to that from signed with 0 as
                        // output level 0.
                        1 => buffer[byte_offset] = (sample + 128) as u8,
                        2 => buffer[byte_offset..][..2].copy_from_slice(&sample.to_le_bytes()),
                        _ => todo!(),
                    }
                    byte_offset += bytes_per_sample as usize;
                }
                Ok(byte_offset)
            }
            AudioFileInner::Symphonia(symphonia_formats::SymphoniaDecodedToPcm {
                ref bytes,
                ..
            }) => {
                let bytes = bytes.get(offset as usize..).ok_or(())?;
                let bytes_to_read = buffer.len().min(bytes.len());
                let bytes = &bytes[..bytes_to_read];
                buffer[..bytes_to_read].copy_from_slice(bytes);
                Ok(bytes_to_read)
            }
            AudioFileInner::CompressedMp3(ref packets) => packets.read_bytes(offset, buffer),
            AudioFileInner::CompressedAac(ref packets) => packets.read_bytes(offset, buffer),
        }
    }

    /// Parses a CAF file holding AAC into its compressed packets, so guests
    /// that feed them to an AudioQueue (FMOD's CodecAudioQueue does) get the
    /// same view of the file as on a real device. Returns `Err(bytes)` when
    /// the input is not AAC-in-CAF, so callers can fall back.
    pub fn read_aac_packets_from_vec(bytes: Vec<u8>) -> Result<Self, Vec<u8>> {
        if bytes.get(..8) != Some(b"caff\0\x01\0\0") {
            return Err(bytes);
        }

        let mut sample_rate = 0.0f64;
        let mut channels: u32 = 0;
        let mut frames_per_packet: u32 = 0;
        let mut packet_sizes: Vec<u32> = Vec::new();
        let mut magic_cookie: Vec<u8> = Vec::new();
        let mut data: Option<&[u8]> = None;

        let mut offset = 8usize;
        while offset + 12 <= bytes.len() {
            let id = &bytes[offset..offset + 4];
            let size = i64::from_be_bytes(bytes[offset + 4..offset + 12].try_into().unwrap());
            let start = offset + 12;
            let end = if size < 0 {
                bytes.len()
            } else {
                match usize::try_from(size)
                    .ok()
                    .and_then(|s| start.checked_add(s))
                {
                    Some(end) if end <= bytes.len() => end,
                    _ => return Err(bytes),
                }
            };
            let payload = &bytes[start..end];
            match id {
                b"desc" if payload.len() >= 32 => {
                    sample_rate = f64::from_be_bytes(payload[..8].try_into().unwrap());
                    let format_id = u32::from_be_bytes(payload[8..12].try_into().unwrap());
                    if format_id != u32::from_be_bytes(*b"aac ") {
                        return Err(bytes);
                    }
                    frames_per_packet = u32::from_be_bytes(payload[20..24].try_into().unwrap());
                    channels = u32::from_be_bytes(payload[24..28].try_into().unwrap());
                }
                b"pakt" if payload.len() >= 24 => {
                    let packet_count =
                        i64::from_be_bytes(payload[..8].try_into().unwrap()).max(0) as usize;
                    let mut pos = 24usize;
                    packet_sizes.reserve(packet_count);
                    for _ in 0..packet_count {
                        let mut value: u64 = 0;
                        let mut read_any = false;
                        while pos < payload.len() {
                            let byte = payload[pos];
                            pos += 1;
                            read_any = true;
                            value = (value << 7) | u64::from(byte & 0x7f);
                            if byte & 0x80 == 0 {
                                break;
                            }
                        }
                        if !read_any {
                            break;
                        }
                        packet_sizes.push(u32::try_from(value).unwrap_or(u32::MAX));
                    }
                }
                b"data" if payload.len() >= 4 => {
                    // The payload starts with a 32-bit edit count.
                    data = Some(&payload[4..]);
                }
                b"kuki" => magic_cookie = payload.to_vec(),
                _ => {}
            }
            offset = end;
        }

        let Some(data) = data else {
            return Err(bytes);
        };
        if packet_sizes.is_empty() || channels == 0 || frames_per_packet == 0 {
            return Err(bytes);
        }

        let mut packet_bytes = Vec::with_capacity(data.len());
        let mut packet_offsets = Vec::with_capacity(packet_sizes.len() + 1);
        packet_offsets.push(0usize);
        for size in packet_sizes {
            let size = size as usize;
            if packet_bytes.len() + size > data.len() {
                return Err(bytes);
            }
            let start = packet_bytes.len();
            packet_bytes.extend_from_slice(&data[start..start + size]);
            packet_offsets.push(packet_bytes.len());
        }
        // Ignore any trailing padding after the last packet.

        Ok(AudioFile(
            AudioFileInner::CompressedAac(CompressedPackets {
                sample_rate,
                channels_per_frame: channels,
                frames_per_packet,
                packet_bytes,
                packet_offsets,
                magic_cookie,
            }),
            caf_user_data(&bytes),
            AudioContainer::Caf,
        ))
    }

    /// Parses an MP3 byte buffer into its compressed MPEG Layer III frame
    /// packets without eagerly decoding the audio to PCM. Returns `Err(bytes)`
    /// if the input does not appear to be an MP3 stream so callers can fall
    /// back without cloning the buffer.
    pub fn read_mp3_packets_from_vec(bytes: Vec<u8>) -> Result<Self, Vec<u8>> {
        let mut pos = 0usize;
        // Skip any leading ID3v2 tags.
        while bytes.get(pos..pos + 3) == Some(b"ID3") && pos + 10 <= bytes.len() {
            let ver_major = bytes[pos + 3];
            let ver_minor = bytes[pos + 4];
            let flags = bytes[pos + 5];
            let s = &bytes[pos + 6..pos + 10];
            if ver_major == 0xff || ver_minor == 0xff || s.iter().any(|&b| (b & 0x80) != 0) {
                break;
            }
            let tag_size = ((s[0] as usize) << 21)
                | ((s[1] as usize) << 14)
                | ((s[2] as usize) << 7)
                | (s[3] as usize);
            let footer = if (flags & 0x10) != 0 { 10 } else { 0 };
            let next = pos
                .saturating_add(10)
                .saturating_add(tag_size)
                .saturating_add(footer);
            if next > bytes.len() {
                return Err(bytes);
            }
            pos = next;
        }

        // Scan forward a bounded distance for the first valid MPEG Layer III
        // frame,
        // requiring a second consecutive frame with the same sample rate when
        // data
        // follows, so random binary files (WAV/CAF/M4A/etc.) are never mistaken
        // for MP3.
        let search_limit = pos.saturating_add(4096).min(bytes.len());
        let mut first_match: Option<(usize, Mp3FrameHeader)> = None;
        let mut i = pos;
        while i + 4 <= search_limit {
            if bytes[i] == 0xff && (bytes[i + 1] & 0xe0) == 0xe0 {
                if let Some(h1) = parse_mp3_frame_header(&bytes[i..]) {
                    if h1.frame_len >= 4 && i + h1.frame_len <= bytes.len() {
                        let next = i + h1.frame_len;
                        let at_end = next == bytes.len()
                            || bytes.get(next..next + 3) == Some(b"TAG")
                            || bytes.get(next..next + 8) == Some(b"APETAGEX");
                        let next_matches =
                            parse_mp3_frame_header(&bytes[next..]).is_some_and(|h2| {
                                h2.sample_rate == h1.sample_rate
                                    && h2.frame_len >= 4
                                    && next + h2.frame_len <= bytes.len()
                            });
                        if at_end || next_matches {
                            first_match = Some((i, h1));
                            break;
                        }
                    }
                }
            }
            i += 1;
        }

        let Some((mut cursor, first_header)) = first_match else {
            return Err(bytes);
        };

        let mut packet_bytes = Vec::with_capacity(bytes.len().saturating_sub(cursor));
        let mut packet_offsets = Vec::new();
        packet_offsets.push(0);
        let mut skipped_vbr_header = false;

        while cursor + 4 <= bytes.len() {
            let Some(h) = parse_mp3_frame_header(&bytes[cursor..]) else {
                break;
            };
            if h.frame_len < 4
                || cursor + h.frame_len > bytes.len()
                || h.sample_rate != first_header.sample_rate
            {
                break;
            }
            let frame = &bytes[cursor..cursor + h.frame_len];
            cursor += h.frame_len;

            // Skip a leading Xing/Info/VBRI VBR metadata frame if another audio
            // frame follows, matching Core Audio's packet table.
            if !skipped_vbr_header && packet_offsets.len() == 1 && cursor + 4 <= bytes.len() {
                let version = (frame[1] >> 3) & 0x3;
                let side_info_len = match (version == 3, h.channels == 1) {
                    (true, false) => 32,
                    (true, true) | (false, false) => 17,
                    (false, true) => 9,
                };
                let xing_off = 4 + side_info_len;
                let is_xing = frame.get(xing_off..xing_off + 4) == Some(b"Xing")
                    || frame.get(xing_off..xing_off + 4) == Some(b"Info")
                    || frame.get(36..40) == Some(b"VBRI");
                if is_xing && parse_mp3_frame_header(&bytes[cursor..]).is_some() {
                    skipped_vbr_header = true;
                    continue;
                }
            }

            packet_bytes.extend_from_slice(frame);
            packet_offsets.push(packet_bytes.len());
        }

        if packet_offsets.len() <= 1 {
            return Err(bytes);
        }

        Ok(AudioFile(
            AudioFileInner::CompressedMp3(CompressedPackets {
                sample_rate: f64::from(first_header.sample_rate),
                channels_per_frame: first_header.channels,
                frames_per_packet: first_header.frames_per_packet,
                packet_bytes,
                packet_offsets,
                magic_cookie: Vec::new(),
            }),
            Vec::new(),
            AudioContainer::Other,
        ))
    }

    pub fn magic_cookie(&self) -> Option<&[u8]> {
        self.compressed_packets()
            .map(|packets| packets.magic_cookie.as_slice())
            .filter(|cookie| !cookie.is_empty())
    }

    pub fn compressed_packets(&self) -> Option<&CompressedPackets> {
        match self.0 {
            AudioFileInner::CompressedMp3(ref packets)
            | AudioFileInner::CompressedAac(ref packets) => Some(packets),
            _ => None,
        }
    }

    /// Decoded AAC frame range after validating a CAF packet table, if present.
    /// A file without such a table exposes all packet frames.
    pub fn aac_frame_range(&self) -> Result<(u64, u64, u64), ()> {
        let packets = match &self.0 {
            AudioFileInner::CompressedAac(packets) => packets,
            _ => return Err(()),
        };
        let total = packets
            .packet_count()
            .checked_mul(u64::from(packets.frames_per_packet))
            .ok_or(())?;
        let Some(table) = self.user_data(u32::from_be_bytes(*b"pakt"), 0) else {
            return Ok((0, total, 0));
        };
        let header = table.get(..24).ok_or(())?;
        let packet_count = i64::from_be_bytes(header[0..8].try_into().unwrap());
        let valid = i64::from_be_bytes(header[8..16].try_into().unwrap());
        let priming = i32::from_be_bytes(header[16..20].try_into().unwrap());
        let remainder = i32::from_be_bytes(header[20..24].try_into().unwrap());
        let (count, valid, priming, remainder) = (
            u64::try_from(packet_count).map_err(|_| ())?,
            u64::try_from(valid).map_err(|_| ())?,
            u64::try_from(priming).map_err(|_| ())?,
            u64::try_from(remainder).map_err(|_| ())?,
        );
        if count != packets.packet_count()
            || priming
                .checked_add(valid)
                .and_then(|x| x.checked_add(remainder))
                != Some(total)
        {
            return Err(());
        }
        Ok((priming, valid, remainder))
    }

    /// Decode sequential raw AAC packets, retaining decoder overlap state.
    /// Only supported AAC-LC packets with consistent sample format are
    /// accepted.
    pub fn decode_aac_to_pcm(&self) -> Result<Vec<u8>, ()> {
        let packets = match &self.0 {
            AudioFileInner::CompressedAac(packets) => packets,
            _ => return Err(()),
        };
        if !packets.sample_rate.is_finite()
            || packets.sample_rate <= 0.0
            || packets.sample_rate > u32::MAX as f64
            || packets.sample_rate.fract() != 0.0
        {
            return Err(());
        }
        let sample_rate = packets.sample_rate as u32;
        let channels = packets.channels_per_frame;
        let bytes_per_frame = usize::try_from(channels)
            .map_err(|_| ())?
            .checked_mul(2)
            .ok_or(())?;
        let expected = usize::try_from(packets.frames_per_packet)
            .map_err(|_| ())?
            .checked_mul(bytes_per_frame)
            .ok_or(())?;
        let (priming, valid, _) = self.aac_frame_range()?;
        let capacity = usize::try_from(packets.packet_count())
            .map_err(|_| ())?
            .checked_mul(expected)
            .ok_or(())?;
        let mut pcm = Vec::new();
        pcm.try_reserve_exact(capacity).map_err(|_| ())?;
        let mut decoder = FrameDecoder::new_aac(sample_rate, channels).ok_or(())?;
        for offsets in packets.packet_offsets.windows(2) {
            let packet = packets.packet_bytes.get(offsets[0]..offsets[1]).ok_or(())?;
            let (samples, actual_rate, actual_channels) = decoder.decode_frame(packet).ok_or(())?;
            if actual_rate != sample_rate
                || actual_channels != channels
                || samples.len() != expected
            {
                return Err(());
            }
            pcm.extend_from_slice(samples);
        }
        let start = usize::try_from(priming)
            .map_err(|_| ())?
            .checked_mul(bytes_per_frame)
            .ok_or(())?;
        let len = usize::try_from(valid)
            .map_err(|_| ())?
            .checked_mul(bytes_per_frame)
            .ok_or(())?;
        let end = start.checked_add(len).ok_or(())?;
        if end > pcm.len() {
            return Err(());
        }
        pcm.copy_within(start..end, 0);
        pcm.truncate(len);
        Ok(pcm)
    }

    pub fn estimated_duration(&self) -> f64 {
        match self.0 {
            AudioFileInner::CompressedMp3(ref packets)
            | AudioFileInner::CompressedAac(ref packets) => {
                packets.packet_count() as f64 * f64::from(packets.frames_per_packet)
                    / packets.sample_rate
            }
            _ => {
                let AudioDescription {
                    sample_rate,
                    bytes_per_packet,
                    frames_per_packet,
                    ..
                } = self.audio_description();
                assert!(bytes_per_packet != 0); // TODO
                self.byte_count() as f64 * frames_per_packet as f64
                    / (bytes_per_packet as f64 * sample_rate)
            }
        }
    }
}

pub mod sound_test;

pub mod sound_trace;

#[cfg(test)]
mod metadata_tests {
    use super::*;

    #[test]
    fn large_id3_tag_does_not_hide_mp3_audio() {
        // Synthetic MPEG-1 Layer III silent frames, no game asset involved.
        let mut frames = Vec::new();
        for _ in 0..4 {
            frames.extend_from_slice(&[0xff, 0xfb, 0x90, 0x64]);
            frames.extend_from_slice(&[0; 413]);
        }
        let reference = decode_audio_track_to_pcm(frames.clone()).unwrap();
        let size = 1_048_600u32;
        let mut tagged = b"ID3\x04\0\0".to_vec();
        for shift in [21, 14, 7, 0] {
            tagged.push(((size >> shift) & 0x7f) as u8);
        }
        tagged.resize(10 + size as usize, 0);
        tagged.extend_from_slice(&frames);
        let decoded = decode_audio_track_to_pcm(tagged).unwrap();
        assert!(!decoded.0.is_empty());
        assert_eq!(decoded, reference);
    }

    #[test]
    fn aiff_big_endian_samples_decode_to_little_endian_pcm() {
        let mut file = b"FORM\0\0\0\x32AIFFCOMM\0\0\0\x12".to_vec();
        file.extend_from_slice(b"\0\x01\0\0\0\x02\0\x10");
        // IEEE 80-bit extended value for 44100 Hz.
        file.extend_from_slice(&[0x40, 0x0e, 0xac, 0x44, 0, 0, 0, 0, 0, 0]);
        file.extend_from_slice(b"SSND\0\0\0\x0c\0\0\0\0\0\0\0\0\x12\x34\xfe\xdc");
        let mut audio = AudioFile::read_from_vec(file).unwrap();
        assert_eq!(audio.audio_description().sample_rate, 44100.0);
        assert_eq!(audio.audio_description().channels_per_frame, 1);
        let mut output = [0; 4];
        assert_eq!(audio.read_bytes(0, &mut output), Ok(4));
        assert_eq!(output, [0x34, 0x12, 0xdc, 0xfe]);
    }

    fn chunk(file: &mut Vec<u8>, id: &[u8; 4], payload: &[u8]) {
        file.extend_from_slice(id);
        file.extend_from_slice(&(payload.len() as i64).to_be_bytes());
        file.extend_from_slice(payload);
    }

    #[test]
    fn caf_markers_survive_decoding_without_byte_swapping() {
        let mut file = b"caff\0\x01\0\0".to_vec();
        let mut description = 44100.0_f64.to_be_bytes().to_vec();
        description.extend_from_slice(b"lpcm");
        for value in [2_u32, 2, 1, 1, 16] {
            description.extend_from_slice(&value.to_be_bytes());
        }
        chunk(&mut file, b"desc", &description);
        let markers = b"\0\0\0\0\x03\0\0\0gbls\0\0\0\0\xd6\x44\x22\x41";
        chunk(&mut file, b"mark", markers);
        chunk(&mut file, b"free", &[0; 4]);
        chunk(&mut file, b"mark", b"second");
        chunk(&mut file, b"data", &[0; 8]);
        let audio = AudioFile::read_from_vec(file).unwrap();
        assert_eq!(
            audio.user_data(u32::from_be_bytes(*b"mark"), 0),
            Some(markers.as_slice())
        );
        assert_eq!(
            audio.user_data(u32::from_be_bytes(*b"mark"), 1),
            Some(b"second".as_slice())
        );
        assert_eq!(audio.user_data(u32::from_be_bytes(*b"mark"), 2), None);
        assert_eq!(audio.user_data(u32::from_be_bytes(*b"data"), 0), None);
        assert_eq!(audio.user_data(u32::from_be_bytes(*b"free"), 0), None);
    }

    #[test]
    fn caf_metadata_handles_truncated_and_unbounded_chunks() {
        for size in [i64::MAX, -2, -1, 10] {
            let mut file = b"caff\0\x01\0\0mark".to_vec();
            file.extend_from_slice(&size.to_be_bytes());
            assert!(caf_user_data(&file).is_empty());
        }
        assert!(caf_user_data(b"RIFF\0\0\0\0WAVE").is_empty());
        assert!(caf_user_data(b"caff\0\x01\0\0mar").is_empty());
    }

    fn synthetic_aac_caf(valid: i64, priming: i32, remainder: i32, bad_packet: bool) -> Vec<u8> {
        let mut file = b"caff\0\x01\0\0".to_vec();
        let mut desc = 44100.0_f64.to_be_bytes().to_vec();
        desc.extend_from_slice(b"aac ");
        for n in [0_u32, 0, 1024, 2, 0] {
            desc.extend_from_slice(&n.to_be_bytes());
        }
        chunk(&mut file, b"desc", &desc);
        let mut table = 2_i64.to_be_bytes().to_vec();
        table.extend_from_slice(&valid.to_be_bytes());
        table.extend_from_slice(&priming.to_be_bytes());
        table.extend_from_slice(&remainder.to_be_bytes());
        table.extend_from_slice(&[6, 6]);
        chunk(&mut file, b"pakt", &table);
        let mut data = vec![0; 4];
        data.extend_from_slice(&[0x21, 0x10, 0x04, 0x60, 0x8c, 0x1c]);
        if bad_packet {
            data.extend_from_slice(&[0xff; 6]);
        } else {
            data.extend_from_slice(&[0x21, 0x10, 0x04, 0x60, 0x8c, 0x1c]);
        }
        chunk(&mut file, b"data", &data);
        file
    }

    #[test]
    fn aac_decodes_packet_table_valid_frames_and_rejects_corruption() {
        let file = AudioFile::read_aac_packets_from_vec(synthetic_aac_caf(2000, 16, 32, false))
            .ok()
            .unwrap();
        assert_eq!(file.aac_frame_range(), Ok((16, 2000, 32)));
        let pcm = file.decode_aac_to_pcm().unwrap();
        assert_eq!(pcm.len(), 2000 * 2 * 2);
        let invalid = AudioFile::read_aac_packets_from_vec(synthetic_aac_caf(2001, 16, 32, false))
            .ok()
            .unwrap();
        assert!(invalid.aac_frame_range().is_err());
        assert!(invalid.decode_aac_to_pcm().is_err());
        let mut bad = AudioFile::read_aac_packets_from_vec(synthetic_aac_caf(2000, 16, 32, true))
            .ok()
            .unwrap();
        if let AudioFileInner::CompressedAac(ref mut packets) = bad.0 {
            packets.packet_offsets[2] = usize::MAX;
        } else {
            unreachable!();
        }
        assert!(bad.decode_aac_to_pcm().is_err());
    }

    #[test]
    fn synthetic_tone_aac_produces_nonzero_stereo_pcm() {
        // Generated using FFmpeg's sine source, not a game asset: 997 Hz,
        // 44.1 kHz, stereo AAC-LC, in a minimal CAF packet container.
        let bytes = include_bytes!("../tests/fixtures/synthetic-997hz-aac.caf").to_vec();
        let file = AudioFile::read_aac_packets_from_vec(bytes).ok().unwrap();
        let packets = file.compressed_packets().unwrap();
        assert_eq!(
            (
                packets.sample_rate,
                packets.channels_per_frame,
                packets.frames_per_packet
            ),
            (44100.0, 2, 1024)
        );
        let pcm = file.decode_aac_to_pcm().unwrap();
        assert_eq!(pcm.len(), packets.packet_count() as usize * 1024 * 2 * 2);
        let samples: Vec<i16> = pcm
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert!(samples.iter().any(|s| s.unsigned_abs() > 200));
        assert!(samples.chunks_exact(2).any(|s| s[0] != 0 && s[1] != 0));
    }

    #[test]
    fn mp3_packets_parse_with_id3_and_decode_frame_by_frame() {
        // 4 synthetic MPEG-1 Layer III 128 kbps 44.1 kHz stereo frames (417
        // bytes each).
        let mut frames = Vec::new();
        for _ in 0..4 {
            frames.extend_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
            frames.extend_from_slice(&[0; 413]);
        }
        let mut tagged = b"ID3\x03\0\0\0\0\0\x10".to_vec();
        tagged.resize(10 + 16, 0);
        tagged.extend_from_slice(&frames);
        // Trailing ID3v1 tag should be ignored.
        tagged.extend_from_slice(b"TAG");
        tagged.resize(tagged.len() + 125, 0);

        let file = AudioFile::read_mp3_packets_from_vec(tagged)
            .ok()
            .expect("should parse MP3 packets");
        assert_eq!(file.packet_count(), 4);
        assert_eq!(file.packet_size_fixed(), 0);
        assert_eq!(file.packet_size_upper_bound(), 417);
        assert_eq!(file.audio_description().sample_rate, 44100.0);
        assert_eq!(file.audio_description().channels_per_frame, 2);
        assert_eq!(file.audio_description().frames_per_packet, 1152);
        let packets = file.compressed_packets().unwrap();
        let mut decoder = FrameDecoder::new_mp3().unwrap();
        for i in 0..4 {
            let (off, len) = packets.packet_info(i).unwrap();
            assert_eq!(len, 417);
            let mut pkt = vec![0u8; len as usize];
            assert_eq!(packets.read_bytes(off, &mut pkt), Ok(417));
            let (pcm, rate, ch) = decoder.decode_frame(&pkt).unwrap();
            assert_eq!(rate, 44100);
            assert_eq!(ch, 2);
            // Each frame must decode to exactly 1152 stereo s16 samples (no
            // accumulation).
            assert_eq!(pcm.len(), 1152 * 4);
        }

        // Non-MP3 data must return Err(original_bytes).
        let not_mp3 = b"RIFF\x24\0\0\0WAVEfmt ".to_vec();
        let returned = AudioFile::read_mp3_packets_from_vec(not_mp3.clone())
            .err()
            .expect("WAV must not parse as MP3");
        assert_eq!(returned, not_mp3);
    }
}
#[derive(Clone)]
#[allow(dead_code)]
pub struct CompressedPackets {
    pub sample_rate: f64,
    pub channels_per_frame: u32,
    pub frames_per_packet: u32,
    pub packet_bytes: Vec<u8>,
    pub packet_offsets: Vec<usize>,
    pub magic_cookie: Vec<u8>,
}

impl CompressedPackets {
    #[allow(dead_code)]
    pub fn packet_count(&self) -> u64 {
        self.packet_offsets.len().saturating_sub(1) as u64
    }

    #[allow(dead_code)]
    pub fn byte_count(&self) -> u64 {
        self.packet_bytes.len() as u64
    }

    #[allow(dead_code)]
    pub fn packet_size_upper_bound(&self) -> u32 {
        self.packet_offsets
            .windows(2)
            .map(|w| (w[1] - w[0]) as u32)
            .max()
            .unwrap_or(0)
    }

    /// Byte offset and size of the packet with the given index, or [None] if
    /// the index is out of range.
    #[allow(dead_code)]
    pub fn packet_info(&self, index: u64) -> Option<(u64, u32)> {
        let index: usize = index.try_into().ok()?;
        if index + 1 >= self.packet_offsets.len() {
            return None;
        }
        let start = self.packet_offsets[index];
        let end = self.packet_offsets[index + 1];
        Some((start as u64, (end - start) as u32))
    }

    #[allow(dead_code)]
    pub fn read_bytes(&self, offset: u64, buffer: &mut [u8]) -> Result<usize, ()> {
        let start = offset as usize;
        let src = self.packet_bytes.get(start..).ok_or(())?;
        let n = buffer.len().min(src.len());
        buffer[..n].copy_from_slice(&src[..n]);
        Ok(n)
    }
}

/// Parses the MPEG-1/2/2.5 Layer III frame header at the start of `bytes`.
/// See ISO/IEC 11172-3 section 2.4.2.3 (and 13818-3 for the lower rates).
#[allow(dead_code)]
pub fn parse_mp3_frame_header(bytes: &[u8]) -> Option<Mp3FrameHeader> {
    let &[b0, b1, b2, b3, ..] = bytes else {
        return None;
    };
    // 11-bit sync word, then version (2 bits) and layer (2 bits).
    if b0 != 0xFF || (b1 & 0xE0) != 0xE0 {
        return None;
    }
    let version = (b1 >> 3) & 0x3; // 0: MPEG-2.5, 2: MPEG-2, 3: MPEG-1
    let layer = (b1 >> 1) & 0x3; // 1: Layer III
    if version == 1 || layer != 1 {
        return None;
    }
    let bitrate_index = usize::from(b2 >> 4);
    let sample_rate_index = usize::from((b2 >> 2) & 0x3);
    // Free-format (0) frames have no length in the header.
    if bitrate_index == 0 || bitrate_index == 15 || sample_rate_index == 3 {
        return None;
    }
    const MPEG1_KBPS: [u32; 15] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ];
    const MPEG2_KBPS: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let (bitrate, sample_rate, frames_per_packet) = match version {
        3 => (
            MPEG1_KBPS[bitrate_index],
            [44100, 48000, 32000][sample_rate_index],
            1152,
        ),
        2 => (
            MPEG2_KBPS[bitrate_index],
            [22050, 24000, 16000][sample_rate_index],
            576,
        ),
        _ => (
            MPEG2_KBPS[bitrate_index],
            [11025, 12000, 8000][sample_rate_index],
            576,
        ),
    };
    let padding = u32::from((b2 >> 1) & 0x1);
    let frame_len = (frames_per_packet / 8) * bitrate * 1000 / sample_rate + padding;
    let channels = if (b3 >> 6) == 3 { 1 } else { 2 };
    Some(Mp3FrameHeader {
        frame_len: frame_len as usize,
        sample_rate,
        channels,
        frames_per_packet,
    })
}

/// The fields of an MPEG audio Layer III frame header that we need.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(dead_code)]
pub struct Mp3FrameHeader {
    /// Length of the whole frame in bytes, header included.
    pub frame_len: usize,
    pub sample_rate: u32,
    pub channels: u32,
    /// 1152 for MPEG-1, 576 for MPEG-2 and MPEG-2.5.
    pub frames_per_packet: u32,
}
