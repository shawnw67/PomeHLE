/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `AudioQueue.h` (Audio Queue Services)
//!
//! The audio playback here is mapped onto OpenAL Soft for convenience.
//! Apple's implementation probably uses Core Audio instead.

use super::audio_converter::AudioStreamPacketDescription;
use crate::abi::{CallFromHost, GuestFunction};
use crate::audio::openal as al;
use crate::audio::openal::al_types::*;
use crate::audio::openal::{OpenAL, OpenALManager};
use crate::audio::{decode_ima4, parse_mp3_frame_header, FrameDecoder};
use crate::dyld::{export_c_func, FunctionExports};
use crate::frameworks::carbon_core::OSStatus;
use crate::frameworks::core_audio_types::{
    debug_fourcc, fourcc, kAudioFormatAppleIMA4, kAudioFormatFlagIsBigEndian,
    kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved, kAudioFormatFlagIsPacked,
    kAudioFormatFlagIsSignedInteger, kAudioFormatLinearPCM, kAudioFormatMPEG4AAC,
    kAudioFormatMPEGLayer3, AudioFormatID, AudioStreamBasicDescription, AudioTimeStamp,
};
use crate::frameworks::core_foundation::cf_run_loop::{
    kCFRunLoopCommonModes, CFRunLoopGetMain, CFRunLoopMode, CFRunLoopRef,
};
use crate::frameworks::foundation::ns_run_loop;
use crate::frameworks::foundation::ns_string::get_static_str;
use crate::mem::{
    guest_size_of, ConstPtr, ConstVoidPtr, GuestUSize, Mem, MutPtr, MutVoidPtr, Ptr, SafeRead,
};
use crate::objc::msg;
use crate::Environment;
use std::collections::{HashMap, VecDeque};

#[derive(Default)]
pub struct State {
    audio_queues: HashMap<AudioQueueRef, AudioQueueHostObject>,
}
impl State {
    fn get(framework_state: &mut crate::frameworks::State) -> &mut Self {
        &mut framework_state.audio_toolbox.audio_queue
    }
    fn get_with_context<'s, 'm: 's>(
        framework_state: &'s mut crate::frameworks::State,
        manager: &'m mut OpenALManager,
    ) -> (&'s mut Self, OpenAL<'s>) {
        (
            &mut framework_state.audio_toolbox.audio_queue,
            framework_state
                .audio_toolbox
                .al_context
                .make_al_context_current(manager),
        )
    }
}

struct OfflineRenderState {
    output_format: AudioStreamBasicDescription,
    decoder: Option<FrameDecoder>,
    pcm_buffer: VecDeque<u8>,
}

struct AudioQueueHostObject {
    format: AudioStreamBasicDescription,
    /// Format the app asked for, before any game-specific format fix-up.
    requested_format_id: AudioFormatID,
    /// Whether buffers turned out to hold MPEG audio even though the app
    /// declared something else (C&C Red Alert declares ".mp3" and expects the
    /// queue to decode it). `None` means the buffers haven't been inspected
    /// yet.
    mp3_detected: Option<bool>,
    /// How many inspected buffers looked like PCM. A queue that starts with
    /// silence must not be written off as PCM before any music arrives.
    mp3_probe_failures: u8,
    mp3_decoder: Option<FrameDecoder>,
    aac_decoder: Option<FrameDecoder>,
    callback_proc: AudioQueueOutputCallback,
    callback_user_data: MutVoidPtr,
    /// Weak reference
    run_loop: CFRunLoopRef,
    volume: f32,
    buffers: Vec<AudioQueueBufferRef>,
    /// There is also a queue of OpenAL buffers, which must be kept in sync:
    /// the nth item in this queue must also be the nth item in the OpenAL
    /// queue, though the OpenAL queue may be shorter.
    buffer_queue: VecDeque<AudioQueueBufferRef>,
    /// Optional packet descriptions passed to `AudioQueueEnqueueBuffer`.
    enqueued_packet_descs: HashMap<AudioQueueBufferRef, Vec<AudioStreamPacketDescription>>,
    /// Per-buffer `(trim_start_frames, trim_end_frames)` passed to
    /// `AudioQueueEnqueueBufferWithParameters`.
    enqueued_trims: HashMap<AudioQueueBufferRef, (u32, u32)>,
    is_running: AudioQueueIsRunning,
    al_source: Option<ALuint>,
    al_unused_buffers: Vec<ALuint>,
    aq_is_running_proc: Option<AudioQueuePropertyListenerProc>,
    aq_is_running_user_data: Option<MutVoidPtr>,
    /// Set when the running state changed and the
    /// `kAudioQueueProperty_IsRunning` listener still has to be called. Core
    /// Audio delivers property listener callbacks from the queue's run loop,
    /// not from inside the call that changed the property, so the
    /// notification is only queued here and `handle_audio_queue` delivers it.
    pending_is_running_notification: bool,
    is_running_handler: bool,
    offline_render: Option<OfflineRenderState>,
    timeline_generation: u64,
    timelines: HashMap<MutVoidPtr, u64>,
    playback: PlaybackClock,
}

/// Mirrors OpenAL buffers until they are unqueued. Positions are expressed in
/// the AudioQueue's sample-rate domain, not the possibly decoded buffer rate.
#[derive(Default)]
struct PlaybackClock {
    completed: f64,
    buffers: VecDeque<(f64, f64)>, // (frames in queue units, queue units per AL frame)
}

impl PlaybackClock {
    fn push(&mut self, frames: u64, scale: f64) {
        self.buffers.push_back((frames as f64 * scale, scale));
    }
    fn unqueue(&mut self) {
        if let Some((frames, _)) = self.buffers.pop_front() {
            self.completed += frames;
        }
    }
    fn position(&self, al_offset: i32, all_processed: bool) -> f64 {
        let pending: f64 = self.buffers.iter().map(|&(frames, _)| frames).sum();
        let scale = self.buffers.front().map_or(1.0, |&(_, scale)| scale);
        let offset = if all_processed {
            pending
        } else {
            (al_offset.max(0) as f64 * scale).min(pending)
        };
        self.completed + offset
    }
    fn reset(&mut self) {
        self.completed = 0.0;
        self.buffers.clear();
    }
}

/// Track whether the audio queue is meant to be running, in order to handle
/// OpenAL stop events caused by running out of data:
/// - If it's running, the OpenAL source can be restarted.
/// - If it's stopping asynchronously, the audio queue stop can be completed.
#[derive(PartialEq, Eq, Clone, Copy)]
enum AudioQueueIsRunning {
    Running,
    Stopping,
    Stopped,
}

#[repr(C, packed)]
pub struct OpaqueAudioQueue {
    _filler: u8,
}
unsafe impl SafeRead for OpaqueAudioQueue {}

pub type AudioQueueRef = MutPtr<OpaqueAudioQueue>;

#[repr(C, packed)]
pub struct AudioQueueBuffer {
    audio_data_bytes_capacity: u32,
    pub audio_data: MutVoidPtr,
    pub audio_data_byte_size: u32,
    user_data: MutVoidPtr,
    packet_description_capacity: u32,
    packet_descriptions: MutVoidPtr,
    packet_description_count: u32,
}
unsafe impl SafeRead for AudioQueueBuffer {}

pub type AudioQueueBufferRef = MutPtr<AudioQueueBuffer>;

/// (*void)(void *in_user_data, AudioQueueRef in_aq, AudioQueueBufferRef in_buf)
pub type AudioQueueOutputCallback = GuestFunction;

type AudioQueueParameterID = u32;
pub const kAudioQueueParam_Volume: AudioQueueParameterID = 1;

type AudioQueueParameterValue = f32;

pub type AudioQueuePropertyID = u32;
pub const kAudioQueueProperty_IsRunning: AudioQueuePropertyID = fourcc(b"aqrn");
const kAudioQueueDeviceProperty_SampleRate: AudioQueuePropertyID = fourcc(b"aqsr");
const kAudioQueueProperty_ChannelLayout: AudioQueuePropertyID = fourcc(b"aqcl");
const kAudioQueueProperty_MagicCookie: AudioQueuePropertyID = fourcc(b"aqmc");
const kAudioQueueProperty_HardwareCodecPolicy: AudioQueuePropertyID = fourcc(b"aqcp");

/// (*void)(void *in_user_data, AudioQueueRef in_aq, AudioQueuePropertyID in_id)
type AudioQueuePropertyListenerProc = GuestFunction;

const kAudioQueueErr_InvalidBuffer: OSStatus = -66687;
const kAudioQueueErr_InvalidOfflineMode: OSStatus = -66626;
const kAudioQueueErr_InvalidPropertySize: OSStatus = -66683;
const kAudioQueueErr_InvalidParameter: OSStatus = -66682;
const kAudioQueueErr_CannotStart: OSStatus = -66681;
const kAudioQueueErr_InvalidDevice: OSStatus = -66680;
const kAudioQueueErr_BufferInQueue: OSStatus = -66679;

pub fn AudioQueueNewOutput(
    env: &mut Environment,
    in_format: ConstPtr<AudioStreamBasicDescription>,
    in_callback_proc: AudioQueueOutputCallback,
    in_user_data: MutVoidPtr,
    in_callback_run_loop: CFRunLoopRef,
    in_callback_run_loop_mode: CFRunLoopMode,
    in_flags: u32,
    out_aq: MutPtr<AudioQueueRef>,
) -> OSStatus {
    // reserved
    assert!(in_flags == 0);
    // NULL is a synonym of kCFRunLoopCommonModes here
    assert!(
        in_callback_run_loop_mode.is_null() || {
            let common_modes = get_static_str(env, kCFRunLoopCommonModes);
            msg![env; in_callback_run_loop_mode isEqual:common_modes]
        }
    );

    let in_callback_run_loop = if in_callback_run_loop.is_null() {
        // FIXME: According to the documentation, "one of the audio queue's
        // internal threads" should be used if you don't specify a run loop.
        // We should have an "internal thread" instead of using the main thread.
        CFRunLoopGetMain(env)
    } else {
        in_callback_run_loop
    };

    let mut format = env.mem.read(in_format);
    let requested_format_id = format.format_id;
    {
        // Copy out of the packed struct: formatting a field in place would
        // take a reference to an unaligned field.
        let (flags, channels, bits, bpf, bpp, fpp, rate) = (
            format.format_flags,
            format.channels_per_frame,
            format.bits_per_channel,
            format.bytes_per_frame,
            format.bytes_per_packet,
            format.frames_per_packet,
            format.sample_rate,
        );
        log!(
            "[AQ-PROBE] NewOutput format_id={} flags={:#x} channels={} bits={} bytes_per_frame={} bytes_per_packet={} frames_per_packet={} sample_rate={}",
            debug_fourcc(format.format_id),
            flags,
            channels,
            bits,
            bpf,
            bpp,
            fpp,
            rate
        );
    }
    if env.bundle.bundle_identifier().starts_with("com.ea.candcra")
        && format.format_id == fourcc(b".mp3")
    {
        log!("Applying game-specific hack for C&C Red Alert: Fixing hardcoded audio format from .mp3 to PCM.");
        format = AudioStreamBasicDescription {
            sample_rate: 44100.0,
            format_id: kAudioFormatLinearPCM,
            format_flags: 12,
            bytes_per_packet: 4,
            frames_per_packet: 1,
            bytes_per_frame: 4,
            channels_per_frame: 2,
            bits_per_channel: 16,
            _reserved: 0,
        }
    }

    let host_object = AudioQueueHostObject {
        format,
        requested_format_id,
        mp3_detected: None,
        mp3_probe_failures: 0,
        mp3_decoder: None,
        aac_decoder: None,
        callback_proc: in_callback_proc,
        callback_user_data: in_user_data,
        run_loop: in_callback_run_loop,
        volume: 1.0,
        buffers: Vec::new(),
        buffer_queue: VecDeque::new(),
        enqueued_packet_descs: HashMap::new(),
        enqueued_trims: HashMap::new(),
        is_running: AudioQueueIsRunning::Stopped,
        al_source: None,
        al_unused_buffers: Vec::new(),
        aq_is_running_proc: None,
        aq_is_running_user_data: None,
        pending_is_running_notification: false,
        is_running_handler: false,
        offline_render: None,
        timeline_generation: 0,
        timelines: HashMap::new(),
        playback: PlaybackClock::default(),
    };

    let aq_ref = env.mem.alloc_and_write(OpaqueAudioQueue { _filler: 0 });
    State::get(&mut env.framework_state)
        .audio_queues
        .insert(aq_ref, host_object);
    env.mem.write(out_aq, aq_ref);

    ns_run_loop::add_audio_queue(env, in_callback_run_loop, aq_ref);

    log_if_broken_audio_format(&format);

    if !is_decodable_queue_format(&format) {
        log_dbg!("Warning: Audio queue {:?} will be ignored because its format is not yet supported: {:#?}", aq_ref, format);
    }

    log_dbg!(
        "AudioQueueNewOutput() for format {:#?}, new audio queue handle: {:?}",
        format,
        aq_ref,
    );

    0 // success
}

pub fn AudioQueueGetParameter(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    in_param_id: AudioQueueParameterID,
    out_value: MutPtr<AudioQueueParameterValue>,
) -> OSStatus {
    return_if_null!(in_aq);

    assert!(in_param_id == kAudioQueueParam_Volume); // others unimplemented

    let state = State::get(&mut env.framework_state);
    let host_object = state.audio_queues.get_mut(&in_aq).unwrap();

    env.mem.write(out_value, host_object.volume);

    0 // success
}

pub fn AudioQueueSetParameter(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    in_param_id: AudioQueueParameterID,
    in_value: AudioQueueParameterValue,
) -> OSStatus {
    return_if_null!(in_aq);

    assert!(in_param_id == kAudioQueueParam_Volume); // others unimplemented

    let state = State::get(&mut env.framework_state);
    let host_object = state.audio_queues.get_mut(&in_aq).unwrap();

    host_object.volume = in_value;
    log_dbg!(
        "AudioQueueSetParameter kAudioQueueParam_Volume is set to {}",
        host_object.volume
    );
    if let Some(al_source) = host_object.al_source {
        let context = env
            .framework_state
            .audio_toolbox
            .make_al_context_current(&mut env.openal_manager);

        // If not clamped (or NaN), OpenAL generates an error.
        // While Apple's docs states that this range is expected,
        // setting outside of range values do not generate errors
        // (tested on both macOS and iOS).
        let in_value = if in_value.is_finite() {
            in_value.clamp(0.0, 1.0)
        } else {
            1.0
        };

        unsafe {
            context.Sourcef(al_source, al::AL_MAX_GAIN, in_value);
            assert!(context.GetError() == 0);
        }
    }

    0 // success
}

fn AudioQueueAllocateBufferWithPacketDescriptions(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    in_buffer_byte_size: GuestUSize,
    in_number_packet_desc: GuestUSize,
    out_buffer: MutPtr<AudioQueueBufferRef>,
) -> OSStatus {
    log!(
        "[AQ] AllocateBufferWithDescs size={} descs={}",
        in_buffer_byte_size,
        in_number_packet_desc
    );
    if in_number_packet_desc == 0 {
        return AudioQueueAllocateBuffer(env, in_aq, in_buffer_byte_size, out_buffer);
    }
    return_if_null!(in_aq);

    let host_object = State::get(&mut env.framework_state)
        .audio_queues
        .get_mut(&in_aq)
        .unwrap();

    let audio_data = env.mem.alloc(in_buffer_byte_size);
    let packet_descs_size =
        in_number_packet_desc.saturating_mul(guest_size_of::<AudioStreamPacketDescription>());
    let packet_descriptions = env.mem.alloc(packet_descs_size);
    let buffer_ptr = env.mem.alloc_and_write(AudioQueueBuffer {
        audio_data_bytes_capacity: in_buffer_byte_size,
        audio_data,
        audio_data_byte_size: 0,
        user_data: Ptr::null(),
        packet_description_capacity: in_number_packet_desc,
        packet_descriptions,
        packet_description_count: 0,
    });
    host_object.buffers.push(buffer_ptr);
    env.mem.write(out_buffer, buffer_ptr);

    0 // success
}

pub fn AudioQueueAllocateBuffer(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    in_buffer_byte_size: GuestUSize,
    out_buffer: MutPtr<AudioQueueBufferRef>,
) -> OSStatus {
    return_if_null!(in_aq);

    let host_object = State::get(&mut env.framework_state)
        .audio_queues
        .get_mut(&in_aq)
        .unwrap();

    let packet_description_capacity = if env
        .bundle
        .bundle_identifier()
        .starts_with("com.ea.candcra")
    {
        log!("Applying game-specific hack for C&C Red Alert: Setting packet description capacity to 1024.");
        1024
    } else {
        0
    };

    let audio_data = env.mem.alloc(in_buffer_byte_size);
    let buffer_ptr = env.mem.alloc_and_write(AudioQueueBuffer {
        audio_data_bytes_capacity: in_buffer_byte_size,
        audio_data,
        audio_data_byte_size: 0,
        user_data: Ptr::null(),
        packet_description_capacity,
        packet_descriptions: Ptr::null(),
        packet_description_count: 0,
    });
    host_object.buffers.push(buffer_ptr);
    env.mem.write(out_buffer, buffer_ptr);

    0 // success
}

fn AudioQueueEnqueueBufferWithParameters(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    in_buffer: AudioQueueBufferRef,
    in_num_packet_descs: u32,
    in_packet_descs: MutVoidPtr,
    in_trim_frames_at_start: u32,
    in_trim_frames_at_end: u32,
    in_num_param_values: u32,
    in_param_values: MutVoidPtr,
    in_start_time: ConstPtr<AudioTimeStamp>,
    out_actual_start_time: MutPtr<AudioTimeStamp>,
) -> OSStatus {
    return_if_null!(in_aq);
    {
        let Some(host_object) = State::get(&mut env.framework_state)
            .audio_queues
            .get(&in_aq)
        else {
            return kAudioQueueErr_InvalidBuffer;
        };
        if !host_object.buffers.contains(&in_buffer) {
            return kAudioQueueErr_InvalidBuffer;
        }
    }

    if in_num_param_values > 0 && !in_param_values.is_null() {
        log_dbg!(
            "AudioQueueEnqueueBufferWithParameters: {} parameter values ignored",
            in_num_param_values
        );
    }
    if !in_start_time.is_null() {
        log_dbg!("AudioQueueEnqueueBufferWithParameters: scheduled start time ignored");
    }

    if !out_actual_start_time.is_null() {
        let host_time = crate::libc::mach::time::mach_absolute_time(env);
        env.mem.write(
            out_actual_start_time,
            AudioTimeStamp {
                sample_time: 0.0,
                host_time,
                rate_scalar: 0.0,
                world_clock_type: 0,
                SMPTE_time: crate::frameworks::core_audio_types::SMPTETime {
                    subframes: 0,
                    subframe_divisor: 0,
                    counter: 0,
                    type_: 0,
                    flags: 0,
                    hours: 0,
                    minutes: 0,
                    seconds: 0,
                    frames: 0,
                },
                flags: 2, // host time valid
                _reserved: 0,
            },
        );
    }

    {
        let host_object = State::get(&mut env.framework_state)
            .audio_queues
            .get_mut(&in_aq)
            .unwrap();
        if in_trim_frames_at_start != 0 || in_trim_frames_at_end != 0 {
            host_object
                .enqueued_trims
                .insert(in_buffer, (in_trim_frames_at_start, in_trim_frames_at_end));
        } else {
            host_object.enqueued_trims.remove(&in_buffer);
        }
    }

    AudioQueueEnqueueBuffer(env, in_aq, in_buffer, in_num_packet_descs, in_packet_descs)
}

/// Compute the `(start, end)` byte range kept after trimming `trim_start_frames`
/// from the front and `trim_end_frames` from the back of decoded PCM bytes.
/// Returns an empty range `(len, len)` only when all frames are trimmed away.
fn trim_pcm_range(
    len: usize,
    bytes_per_frame: usize,
    trim_start_frames: u32,
    trim_end_frames: u32,
) -> (usize, usize) {
    if bytes_per_frame == 0 || len == 0 {
        return (0, 0);
    }
    let start = (trim_start_frames as usize)
        .saturating_mul(bytes_per_frame)
        .min(len);
    let remaining = len - start;
    let end_trim = (trim_end_frames as usize)
        .saturating_mul(bytes_per_frame)
        .min(remaining);
    let end = len - end_trim;
    (start, end)
}

pub fn AudioQueueEnqueueBuffer(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    in_buffer: AudioQueueBufferRef,
    in_num_packet_descs: u32,
    in_packet_descs: MutVoidPtr,
) -> OSStatus {
    return_if_null!(in_aq);

    let packet_descs = if in_num_packet_descs > 0 && !in_packet_descs.is_null() {
        let ptr: ConstPtr<AudioStreamPacketDescription> = in_packet_descs.cast().cast_const();
        Some(
            (0..in_num_packet_descs)
                .map(|i| env.mem.read(ptr + i))
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };

    let host_object = State::get(&mut env.framework_state)
        .audio_queues
        .get_mut(&in_aq)
        .unwrap();

    if !host_object.buffers.contains(&in_buffer) {
        return kAudioQueueErr_InvalidBuffer;
    }

    if let Some(descs) = packet_descs {
        host_object.enqueued_packet_descs.insert(in_buffer, descs);
    } else {
        host_object.enqueued_packet_descs.remove(&in_buffer);
    }
    host_object.buffer_queue.push_back(in_buffer);
    log_dbg!("New buffer enqueued: {:?}", in_buffer);

    0 // success
}

fn AudioQueueAddPropertyListener(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    in_id: AudioQueuePropertyID,
    in_proc: AudioQueuePropertyListenerProc,
    in_user_data: MutVoidPtr,
) -> OSStatus {
    return_if_null!(in_aq);

    if in_id == kAudioQueueProperty_IsRunning {
        let host_object = State::get(&mut env.framework_state)
            .audio_queues
            .get_mut(&in_aq)
            .unwrap();

        host_object.aq_is_running_proc = Some(in_proc);
        host_object.aq_is_running_user_data = Some(in_user_data);
    } else {
        log!(
            "TODO: AudioQueueAddPropertyListener({:?}, {}, {:?}, {:?})",
            in_aq,
            debug_fourcc(in_id),
            in_proc,
            in_user_data
        );
    }
    0 // success
}
fn AudioQueueRemovePropertyListener(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    in_id: AudioQueuePropertyID,
    in_proc: AudioQueuePropertyListenerProc,
    in_user_data: MutVoidPtr,
) -> OSStatus {
    return_if_null!(in_aq);

    if in_id == kAudioQueueProperty_IsRunning {
        // The running state may have changed while this listener was still
        // registered, e.g. an app that stops a queue and then unregisters its
        // listener in the same function. Deliver that change first, otherwise
        // the app never hears about it.
        deliver_pending_is_running_notification(env, in_aq);

        let host_object = State::get(&mut env.framework_state)
            .audio_queues
            .get_mut(&in_aq)
            .unwrap();

        host_object.aq_is_running_proc = None;
        host_object.aq_is_running_user_data = None;
    } else {
        log!(
            "TODO: AudioQueueRemovePropertyListener({:?}, {}, {:?}, {:?})",
            in_aq,
            debug_fourcc(in_id),
            in_proc,
            in_user_data
        );
    }
    0 // success
}

fn property_size(property_id: AudioQueuePropertyID) -> GuestUSize {
    match property_id {
        kAudioQueueProperty_IsRunning => guest_size_of::<u32>(),
        kAudioQueueDeviceProperty_SampleRate => guest_size_of::<f64>(),
        _ => unimplemented!("Unimplemented property ID: {}", debug_fourcc(property_id)),
    }
}

fn AudioQueueGetPropertySize(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    in_property_id: AudioQueuePropertyID,
    out_data_size: MutPtr<u32>,
) -> OSStatus {
    return_if_null!(in_aq);

    env.mem.write(out_data_size, property_size(in_property_id));
    0 // success
}

fn AudioQueueGetProperty(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    in_property_id: AudioQueuePropertyID,
    out_property_data: MutVoidPtr,
    io_data_size: MutPtr<u32>,
) -> OSStatus {
    return_if_null!(in_aq);

    let required_size = property_size(in_property_id);
    if env.mem.read(io_data_size) != required_size {
        log!("Warning: AudioQueueGetProperty() failed");
        return kAudioQueueErr_InvalidPropertySize;
    }

    let host_object = State::get(&mut env.framework_state)
        .audio_queues
        .get_mut(&in_aq)
        .unwrap();

    match in_property_id {
        kAudioQueueProperty_IsRunning => {
            let is_running: u32 = match host_object.is_running {
                AudioQueueIsRunning::Running => 1,
                AudioQueueIsRunning::Stopping => 1,
                AudioQueueIsRunning::Stopped => 0,
            };
            env.mem.write(out_property_data.cast(), is_running);
        }
        kAudioQueueDeviceProperty_SampleRate => {
            // Apple's `aqsr` reports the associated audio device's rate. It
            // can differ from the AudioQueue input stream rate when OpenAL
            // resamples, so query the actual device rather than `format`.
            let device = env
                .framework_state
                .audio_toolbox
                .al_context
                .get_context(&mut env.openal_manager)
                .GetContextsDevice();
            let mut rate = 0;
            unsafe {
                al::alcGetError(device); // clear stale errors
                al::alcGetIntegerv(device, al::ALC_FREQUENCY, 1, &mut rate);
                if al::alcGetError(device) != 0 || rate <= 0 {
                    return kAudioQueueErr_InvalidDevice;
                }
            }
            env.mem.write(out_property_data.cast(), f64::from(rate));
        }
        _ => unreachable!(),
    }

    0 // success
}

fn AudioQueueSetProperty(
    _env: &mut Environment,
    in_aq: AudioQueueRef,
    in_property_id: AudioQueuePropertyID,
    in_property_data: ConstVoidPtr,
    io_data_size: MutPtr<u32>,
) -> OSStatus {
    if matches!(
        in_property_id,
        kAudioQueueProperty_ChannelLayout
            | kAudioQueueProperty_MagicCookie
            | kAudioQueueProperty_HardwareCodecPolicy
    ) {
        log_dbg!(
            "AudioQueueSetProperty({:?}, {}, {:?}, {:?}) -> 0",
            in_aq,
            debug_fourcc(in_property_id),
            in_property_data,
            io_data_size
        );
        return 0;
    }

    log!(
        "TODO: AudioQueueSetProperty({:?}, {}, {:?}, {:?}) -> kAudioQueueErr_InvalidDevice",
        in_aq,
        debug_fourcc(in_property_id),
        in_property_data,
        io_data_size
    );

    // Error value shouldn't matter that much,
    // this one is closest to a notion of "unsupported"
    kAudioQueueErr_InvalidDevice
}

pub fn log_if_broken_audio_format(format: &AudioStreamBasicDescription) {
    let bytes_per_channel = format.bits_per_channel / 8;
    let expected_bytes_per_packet = format.bytes_per_frame * format.frames_per_packet;
    let expected_bytes_per_frame = format.channels_per_frame * bytes_per_channel;
    if format.bytes_per_packet < expected_bytes_per_packet
        || format.bytes_per_frame < expected_bytes_per_frame
    {
        log!(
            "Warning: Stream format has non-sensical values: {:?}",
            format
        );
    }
}

/// Check if the format of an audio queue is one we currently support.
/// If not, we should skip trying to play it rather than crash.
pub fn is_supported_audio_format(format: &AudioStreamBasicDescription) -> bool {
    let &AudioStreamBasicDescription {
        format_id,
        format_flags,
        channels_per_frame,
        bits_per_channel,
        bytes_per_frame,
        sample_rate,
        ..
    } = format;
    match format_id {
        kAudioFormatAppleIMA4 => (channels_per_frame == 1) || (channels_per_frame == 2),
        kAudioFormatLinearPCM => {
            // TODO: support more PCM formats
            (channels_per_frame == 1 || channels_per_frame == 2)
                && (bits_per_channel == 8 || bits_per_channel == 16 || bits_per_channel == 32)
                && sample_rate.is_finite()
                && sample_rate > 0.0
                && sample_rate <= f64::from(i32::MAX)
                && bytes_per_frame >= bits_per_channel / 8
                && bytes_per_frame <= channels_per_frame * (bits_per_channel / 8)
                && bytes_per_frame.is_multiple_of(bits_per_channel / 8)
                // Non-interleaved frames only hold one channel. Resident Evil
                // 4 and Mercenaries VS. use such a format, but give all the
                // channels to decode_buffer in one buffer.
                && (channels_per_frame == 1
                    || format_flags & kAudioFormatFlagIsNonInterleaved == 0
                    || bytes_per_frame == bits_per_channel / 8)
                && (bits_per_channel != 32
                    || format_flags & (kAudioFormatFlagIsFloat | kAudioFormatFlagIsSignedInteger)
                        != 0)
                && ((format_flags & kAudioFormatFlagIsPacked) != 0
                    || ((bits_per_channel / 8) * channels_per_frame) == bytes_per_frame)
                && (format_flags & kAudioFormatFlagIsBigEndian) == 0
                && ((format_flags & kAudioFormatFlagIsFloat) == 0
                    || (bits_per_channel == 32 && bytes_per_frame == channels_per_frame * 4))
        }
        _ => false,
    }
}

/// Formats the AudioQueue playback path can decode itself (PCM/IMA4 plus the
/// compressed MPEG formats handled by [FrameDecoder]).
pub fn is_decodable_queue_format(format: &AudioStreamBasicDescription) -> bool {
    is_supported_audio_format(format)
        || format.format_id == kAudioFormatMPEG4AAC
        || format.format_id == kAudioFormatMPEGLayer3
        || format.format_id == fourcc(b"aac ")
        || format.format_id == fourcc(b".mp3")
}

/// Decode an [AudioQueueBuffer] or [super::audio_unit::AudioBuffer]'s content
/// to raw PCM suitable for an OpenAL buffer.
pub fn decode_buffer(
    mem: &Mem,
    format: &AudioStreamBasicDescription,
    audio_data: MutPtr<u8>,
    audio_data_byte_size: GuestUSize,
) -> (ALenum, ALsizei, Vec<u8>) {
    let data_slice = mem.bytes_at(audio_data, audio_data_byte_size);

    assert!(is_supported_audio_format(format));

    match format.format_id {
        kAudioFormatAppleIMA4 => {
            assert!(data_slice.len().is_multiple_of(34));
            let mut out_pcm = Vec::<u8>::with_capacity((data_slice.len() / 34) * 64 * 2);
            let packets = data_slice.chunks(34);

            if format.channels_per_frame == 1 {
                for packet in packets {
                    let pcm_packet: [i16; 64] = decode_ima4(packet.try_into().unwrap());
                    let pcm_bytes: &[u8] = unsafe {
                        std::slice::from_raw_parts(pcm_packet.as_ptr() as *const u8, 128)
                    };
                    out_pcm.extend_from_slice(pcm_bytes);
                }

                (al::AL_FORMAT_MONO16, format.sample_rate as ALsizei, out_pcm)
            } else {
                let mut peekable_packets = packets.peekable();
                while peekable_packets.peek().is_some() {
                    let left = peekable_packets.next().unwrap();
                    let left_pcm_packet: [i16; 64] = decode_ima4(left.try_into().unwrap());
                    let right = peekable_packets.next().unwrap();
                    let right_pcm_packet: [i16; 64] = decode_ima4(right.try_into().unwrap());
                    for (l, r) in left_pcm_packet.iter().zip(right_pcm_packet.iter()) {
                        out_pcm.extend_from_slice(&l.to_le_bytes());
                        out_pcm.extend_from_slice(&r.to_le_bytes());
                    }
                }

                (
                    al::AL_FORMAT_STEREO16,
                    format.sample_rate as ALsizei,
                    out_pcm,
                )
            }
        }
        kAudioFormatLinearPCM => {
            if format.format_flags & kAudioFormatFlagIsFloat != 0 {
                let bytes_per_frame = format.bytes_per_frame as usize;
                let complete_bytes = data_slice.len() / bytes_per_frame * bytes_per_frame;
                let converted = float_pcm_to_i16(&data_slice[..complete_bytes]);
                let al_format = if format.channels_per_frame == 1 {
                    al::AL_FORMAT_MONO16
                } else {
                    al::AL_FORMAT_STEREO16
                };
                return (al_format, format.sample_rate as ALsizei, converted);
            }
            // The end of the data might be misaligned (this happens in Crash
            // Bandicoot Nitro Kart 3D somehow).
            let misaligned_by = data_slice.len() % (format.bytes_per_frame as usize);
            let data_slice = if misaligned_by != 0 {
                &data_slice[..data_slice.len() - misaligned_by]
            } else {
                data_slice
            };

            let bytes_per_channel = format.bits_per_channel / 8;
            let actual_bytes_per_frame = format.channels_per_frame * bytes_per_channel;
            let actual_channels_per_frame = format.bytes_per_frame / bytes_per_channel;

            // In case the audio format has inconsistent values, we apply some
            // processing before passing it to OpenAL.
            // This is the case in Resident Evil 4
            let processed_data: Vec<u8> = if actual_bytes_per_frame == format.bytes_per_frame {
                data_slice.to_owned()
            } else {
                let actual_frame_count = data_slice.len() / actual_bytes_per_frame as usize;
                let processed_frame_count = format.bytes_per_frame as usize * actual_frame_count;
                let mut processed_data = Vec::<u8>::with_capacity(processed_frame_count);
                let frames = data_slice
                    .chunks(actual_bytes_per_frame as usize)
                    // Fetch only frame bytes
                    .map(|frame| &frame[frame.len() - format.bytes_per_frame as usize..]);
                // It's been observed in Resident Evil 4 that, although the
                // audio format doesn't say anything about it being in big
                // endian, the data in the buffer has their values in big
                // endian and must be converted to little endian before
                // passing them to OpenAL. Resident Evil: Mercenaries VS. uses
                // the same format with little endian data though, so for
                // 16-bit samples, the byte order that gives the smoother
                // signal is used.
                let big_endian =
                    format.bytes_per_frame != 2 || is_smoother_as_big_endian_16(frames.clone());
                for frame_bytes in frames {
                    if !big_endian {
                        processed_data.extend_from_slice(frame_bytes);
                        continue;
                    }
                    // Change from big to little endian
                    match format.bytes_per_frame {
                        1 => processed_data.extend(
                            &u8::from_be_bytes(frame_bytes.try_into().unwrap()).to_le_bytes(),
                        ),
                        2 => processed_data.extend_from_slice(
                            &u16::from_be_bytes(frame_bytes.try_into().unwrap()).to_le_bytes(),
                        ),
                        4 => processed_data.extend_from_slice(
                            &u32::from_be_bytes(frame_bytes.try_into().unwrap()).to_le_bytes(),
                        ),
                        8 => processed_data.extend_from_slice(
                            &u64::from_be_bytes(frame_bytes.try_into().unwrap()).to_le_bytes(),
                        ),
                        16 => processed_data.extend_from_slice(
                            &u128::from_be_bytes(frame_bytes.try_into().unwrap()).to_le_bytes(),
                        ),
                        _ => unimplemented!(),
                    };
                }
                processed_data
            };

            let f = match (actual_channels_per_frame, format.bits_per_channel) {
                (1, 8) => al::AL_FORMAT_MONO8,
                (1, 16) => al::AL_FORMAT_MONO16,
                (2, 8) => al::AL_FORMAT_STEREO8,
                (2, 16) => al::AL_FORMAT_STEREO16,
                (channels @ (1 | 2), 32) => {
                    let data = signed_pcm32_to_i16(&processed_data);
                    let format_id = if channels == 1 {
                        al::AL_FORMAT_MONO16
                    } else {
                        al::AL_FORMAT_STEREO16
                    };
                    return (format_id, format.sample_rate as ALsizei, data);
                }
                _ => unreachable!(),
            };
            (f, format.sample_rate as ALsizei, processed_data)
        }
        _ => unreachable!(),
    }
}

/// Decodes every MPEG audio frame found in `raw` with a stateful decoder,
/// returning interleaved 16-bit PCM. Returns `None` unless at least two valid,
/// contiguous-enough frames are found: a PCM buffer that happens to contain
/// 0xFF 0xEx bytes must not be mistaken for MPEG audio.
fn try_decode_mp3_buffer(
    raw: &[u8],
    decoder: &mut Option<FrameDecoder>,
) -> Option<(ALenum, ALsizei, Vec<u8>)> {
    let mut frames = Vec::new();
    let mut pos = 0;
    while pos + 4 <= raw.len() {
        if let Some(header) = parse_mp3_frame_header(&raw[pos..]) {
            let end = pos + header.frame_len;
            if header.frame_len >= 4 && end <= raw.len() {
                frames.push((pos, end));
                pos = end;
                continue;
            }
        }
        pos += 1;
    }
    if frames.len() < 2 {
        return None;
    }
    if decoder.is_none() {
        *decoder = FrameDecoder::new_mp3();
    }
    let decoder = decoder.as_mut()?;
    let mut pcm = Vec::new();
    let mut rate = 0u32;
    let mut channels = 0u32;
    for (start, end) in frames {
        if let Some((frame_pcm, frame_rate, frame_channels)) =
            decoder.decode_frame(&raw[start..end])
        {
            rate = frame_rate;
            channels = frame_channels;
            pcm.extend_from_slice(frame_pcm);
        }
    }
    if pcm.is_empty() {
        return None;
    }
    let al_format = if channels == 1 {
        al::AL_FORMAT_MONO16
    } else {
        al::AL_FORMAT_STEREO16
    };
    Some((al_format, rate as ALsizei, pcm))
}

fn signed_pcm32_to_i16(input: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(input.len() / 2);
    for &sample in input.as_chunks::<4>().0 {
        output.extend_from_slice(&((i32::from_le_bytes(sample) >> 16) as i16).to_le_bytes());
    }
    output
}

pub(super) fn float_pcm_to_i16(input: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(input.len() / 2);
    for &sample in input.as_chunks::<4>().0 {
        let value = f32::from_le_bytes(sample);
        let value = if value.is_nan() {
            0.0
        } else {
            value.clamp(-1.0, 1.0)
        };
        let pcm = (value * 32767.0).round() as i16;
        output.extend_from_slice(&pcm.to_le_bytes());
    }
    output
}

#[cfg(test)]
#[test]
fn float_pcm_conversion_handles_clipping_and_nan() {
    let input: Vec<u8> = [-2.0_f32, -0.5, 0.0, 0.5, 2.0, f32::NAN]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    let converted = float_pcm_to_i16(&input);
    let samples: Vec<i16> = converted
        .chunks_exact(2)
        .map(|bytes| i16::from_le_bytes(bytes.try_into().unwrap()))
        .collect();
    assert_eq!(samples, [-32767, -16384, 0, 16384, 32767, 0]);
}

#[cfg(test)]
#[test]
fn signed_pcm32_conversion_preserves_sample_sign() {
    let input: Vec<u8> = [i32::MIN, -65536, 0, 65536, i32::MAX]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let converted = signed_pcm32_to_i16(&input);
    let samples: Vec<i16> = converted
        .as_chunks::<2>()
        .0
        .iter()
        .map(|bytes| i16::from_le_bytes(*bytes))
        .collect();
    assert_eq!(samples, [i16::MIN, -1, 0, 1, i16::MAX]);
}

#[cfg(test)]
#[test]
fn planar_stereo_is_not_misidentified_as_interleaved() {
    let mut format = AudioStreamBasicDescription {
        sample_rate: 44100.0,
        format_id: kAudioFormatLinearPCM,
        format_flags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
        bytes_per_packet: 4,
        frames_per_packet: 1,
        bytes_per_frame: 4,
        channels_per_frame: 2,
        bits_per_channel: 16,
        _reserved: 0,
    };
    assert!(is_supported_audio_format(&format));
    format.format_flags |= kAudioFormatFlagIsNonInterleaved;
    assert!(!is_supported_audio_format(&format));
    // Resident Evil: Mercenaries VS.
    format.bytes_per_frame = 2;
    assert!(is_supported_audio_format(&format));
    format.format_flags = kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked;
    format.bytes_per_frame = 0;
    assert!(!is_supported_audio_format(&format));
    format.bytes_per_frame = 8;
    assert!(!is_supported_audio_format(&format));
    format.bytes_per_frame = 4;
    format.sample_rate = f64::NAN;
    assert!(!is_supported_audio_format(&format));
}

#[cfg(test)]
#[test]
fn mono_pcm32_decodes_to_mono16() {
    let format = AudioStreamBasicDescription {
        sample_rate: 44100.0,
        format_id: kAudioFormatLinearPCM,
        format_flags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
        bytes_per_packet: 4,
        frames_per_packet: 1,
        bytes_per_frame: 4,
        channels_per_frame: 1,
        bits_per_channel: 32,
        _reserved: 0,
    };
    let mut mem = Mem::new();
    mem.set_null_segment_size(crate::mem::PAGE_SIZE);
    let data = mem.alloc(8);
    mem.bytes_at_mut(data.cast(), 8)
        .copy_from_slice(&[0, 0, 0, 128, 0, 0, 255, 127]);
    assert!(is_supported_audio_format(&format));
    let (output_format, rate, decoded) = decode_buffer(&mem, &format, data.cast(), 8);
    assert_eq!(output_format, al::AL_FORMAT_MONO16);
    assert_eq!(rate, 44100);
    assert_eq!(decoded, [0, 128, 255, 127]);
    mem.free(data);
}

/// Guesses whether 16-bit samples are big endian, by which byte order makes
/// consecutive samples closer to each other: audio is a fairly smooth signal,
/// but with the wrong byte order it looks like noise.
fn is_smoother_as_big_endian_16<'a>(samples: impl Iterator<Item = &'a [u8]>) -> bool {
    let mut previous: Option<(i16, i16)> = None;
    let (mut big_endian_roughness, mut little_endian_roughness) = (0u64, 0u64);
    for sample in samples {
        let sample: [u8; 2] = sample.try_into().unwrap();
        let current = (i16::from_be_bytes(sample), i16::from_le_bytes(sample));
        if let Some(previous) = previous {
            big_endian_roughness += previous.0.abs_diff(current.0) as u64;
            little_endian_roughness += previous.1.abs_diff(current.1) as u64;
        }
        previous = Some(current);
    }
    big_endian_roughness < little_endian_roughness
}

/// Ensure an audio queue has an OpenAL source and at least one queued OpenAL
/// buffer.
fn prime_audio_queue(env: &mut Environment, in_aq: AudioQueueRef) -> Result<(), ()> {
    let (state, context) =
        State::get_with_context(&mut env.framework_state, &mut env.openal_manager);

    let host_object = state.audio_queues.get_mut(&in_aq).unwrap();

    if !is_decodable_queue_format(&host_object.format) {
        return Err(());
    }

    if host_object.al_source.is_none() {
        // If not clamped (or NaN), OpenAL generates an error.
        // While Apple's docs states that this range is expected,
        // setting outside of range values do not generate errors
        // (tested on both macOS and iOS).
        let volume = if host_object.volume.is_finite() {
            host_object.volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let mut al_source = 0;
        let err = unsafe {
            while context.GetError() != 0 {}
            context.GenSources(1, &mut al_source);
            let err = context.GetError();
            if err == 0 && al_source != 0 {
                context.Sourcef(al_source, al::AL_MAX_GAIN, volume);
                context.GetError()
            } else {
                err
            }
        };
        if err != 0 || al_source == 0 {
            log!(
                "Warning: prime_audio_queue({:?}) failed to allocate OpenAL source (err={:#x}, volume={})",
                in_aq,
                err,
                volume
            );
            return Err(());
        }
        host_object.al_source = Some(al_source);
    }
    let al_source = host_object.al_source.unwrap();

    loop {
        let mut al_buffers_queued = 0;
        let mut al_buffers_processed = 0;
        unsafe {
            context.GetSourcei(al_source, al::AL_BUFFERS_QUEUED, &mut al_buffers_queued);
            context.GetSourcei(
                al_source,
                al::AL_BUFFERS_PROCESSED,
                &mut al_buffers_processed,
            );
            assert!(context.GetError() == 0);
        }
        let al_buffers_queued: usize = al_buffers_queued.try_into().unwrap();
        let al_buffers_processed: usize = al_buffers_processed.try_into().unwrap();

        assert!(al_buffers_queued <= host_object.buffer_queue.len());
        let unprocessed_buffers = al_buffers_queued - al_buffers_processed;

        if unprocessed_buffers > 1 || al_buffers_queued == host_object.buffer_queue.len() {
            break;
        }

        let next_buffer_idx = al_buffers_queued;
        let next_buffer_ref = host_object.buffer_queue[next_buffer_idx];
        let next_buffer = env.mem.read(next_buffer_ref);

        log_dbg!(
            "Decoding buffer {:?} for queue {:?}",
            next_buffer_ref,
            in_aq
        );

        let next_al_buffer = host_object.al_unused_buffers.pop().unwrap_or_else(|| {
            let mut al_buffer = 0;
            unsafe { context.GenBuffers(1, &mut al_buffer) };
            assert!(unsafe { context.GetError() } == 0);
            al_buffer
        });

        let is_aac_like = host_object.requested_format_id == kAudioFormatMPEG4AAC
            || host_object.requested_format_id == fourcc(b"aac ");
        let decoded_aac = if is_aac_like {
            let raw = env.mem.bytes_at(
                next_buffer.audio_data.cast(),
                next_buffer.audio_data_byte_size,
            );
            let descs = host_object.enqueued_packet_descs.remove(&next_buffer_ref);
            if host_object.aac_decoder.is_none() {
                host_object.aac_decoder = FrameDecoder::new_aac(
                    host_object.format.sample_rate as u32,
                    host_object.format.channels_per_frame,
                );
            }
            let mut pcm = Vec::new();
            let mut rate = 0u32;
            let mut channels = 0u32;
            if let Some(decoder) = host_object.aac_decoder.as_mut() {
                if let Some(descs) = descs {
                    for desc in descs {
                        let start = desc.mStartOffset.max(0) as usize;
                        let len = desc.mDataByteSize as usize;
                        if let Some(pkt) = raw.get(start..start.saturating_add(len)) {
                            if let Some((frame_pcm, frame_rate, frame_channels)) =
                                decoder.decode_frame(pkt)
                            {
                                rate = frame_rate;
                                channels = frame_channels;
                                pcm.extend_from_slice(frame_pcm);
                            }
                        }
                    }
                } else if !raw.is_empty() {
                    if let Some((frame_pcm, frame_rate, frame_channels)) = decoder.decode_frame(raw)
                    {
                        rate = frame_rate;
                        channels = frame_channels;
                        pcm.extend_from_slice(frame_pcm);
                    }
                }
            }
            if pcm.is_empty() {
                log_dbg!("AudioQueue {:?}: AAC buffer had no decodable frames", in_aq);
                Some((
                    al::AL_FORMAT_STEREO16,
                    host_object.format.sample_rate as ALsizei,
                    vec![0u8; 1024],
                ))
            } else {
                let al_format = if channels == 1 {
                    al::AL_FORMAT_MONO16
                } else {
                    al::AL_FORMAT_STEREO16
                };
                Some((al_format, rate as ALsizei, pcm))
            }
        } else {
            None
        };

        let is_mp3_like = (host_object.requested_format_id == fourcc(b".mp3")
            || host_object.requested_format_id == kAudioFormatMPEGLayer3)
            && host_object.mp3_detected != Some(false);
        let decoded_mp3 = if is_mp3_like {
            let raw = env.mem.bytes_at(
                next_buffer.audio_data.cast(),
                next_buffer.audio_data_byte_size,
            );
            let decoded = try_decode_mp3_buffer(raw, &mut host_object.mp3_decoder);
            if decoded.is_some() {
                if host_object.mp3_detected != Some(true) {
                    log!(
                        "AudioQueue {:?}: decoding MPEG audio, despite the app declaring {}",
                        in_aq,
                        debug_fourcc(host_object.requested_format_id)
                    );
                }
                host_object.mp3_detected = Some(true);
                host_object.mp3_probe_failures = 0;
            } else if host_object.mp3_detected.is_none() {
                host_object.mp3_probe_failures = host_object.mp3_probe_failures.saturating_add(1);
                if host_object.mp3_probe_failures >= 8 {
                    host_object.mp3_detected = Some(false);
                    log!(
                        "AudioQueue {:?}: buffers are not MPEG audio despite the app declaring {}; treating them as PCM",
                        in_aq,
                        debug_fourcc(host_object.requested_format_id)
                    );
                }
            }
            decoded
        } else {
            None
        };

        let (trim_start, trim_end) = host_object
            .enqueued_trims
            .remove(&next_buffer_ref)
            .unwrap_or((0, 0));
        let (al_format, al_frequency, mut data) = match decoded_aac.or(decoded_mp3) {
            Some(decoded) => decoded,
            // A queue we already know carries MPEG audio sometimes gets a
            // buffer with no complete frame in it. Play a moment of silence
            // rather than interpreting compressed bytes as PCM, which would
            // come out as a burst of noise.
            None if host_object.mp3_detected == Some(true) => {
                (al::AL_FORMAT_STEREO16, 44100, vec![0u8; 1024])
            }
            None => decode_buffer(
                &env.mem,
                &host_object.format,
                next_buffer.audio_data.cast(),
                next_buffer.audio_data_byte_size,
            ),
        };
        let bytes_per_frame = match al_format {
            al::AL_FORMAT_MONO8 => 1,
            al::AL_FORMAT_STEREO8 | al::AL_FORMAT_MONO16 => 2,
            al::AL_FORMAT_STEREO16 => 4,
            _ => unreachable!("unexpected decoded OpenAL format"),
        };
        if trim_start != 0 || trim_end != 0 {
            let (s, e) = trim_pcm_range(data.len(), bytes_per_frame, trim_start, trim_end);
            data.truncate(e);
            if s > 0 {
                data.drain(..s.min(data.len()));
            }
            if data.is_empty() {
                data = vec![0u8; bytes_per_frame * 64];
            }
        }
        unsafe {
            context.BufferData(
                next_al_buffer,
                al_format,
                data.as_ptr() as *const ALvoid,
                data.len().try_into().unwrap(),
                al_frequency,
            )
        };
        unsafe { context.SourceQueueBuffers(al_source, 1, &next_al_buffer) };
        assert!(unsafe { context.GetError() } == 0);
        let scale = host_object.format.sample_rate / f64::from(al_frequency);
        host_object
            .playback
            .push((data.len() / bytes_per_frame) as u64, scale);
    }
    Ok(())
}

fn unqueue_buffers<F: FnMut(ALuint)>(al_source: ALuint, context: &OpenAL<'_>, mut callback: F) {
    loop {
        let mut al_buffers_processed = 0;
        unsafe {
            context.GetSourcei(
                al_source,
                al::AL_BUFFERS_PROCESSED,
                &mut al_buffers_processed,
            );
            assert!(context.GetError() == 0);
        }
        if al_buffers_processed == 0 {
            break;
        }

        let mut al_buffer = 0;
        unsafe {
            context.SourceUnqueueBuffers(al_source, 1, &mut al_buffer);
            assert!(context.GetError() == 0);
        }

        callback(al_buffer);
    }
}

/// For use by `NSRunLoop`: check the status of an audio queue, recycle buffers,
/// call callbacks, push new buffers etc.
pub fn handle_audio_queue(env: &mut Environment, in_aq: AudioQueueRef) {
    // Property listener callbacks are delivered from the run loop, so this
    // happens before any of the early returns below.
    deliver_pending_is_running_notification(env, in_aq);

    // Offline-render and unstarted queues don't use OpenAL; bail out before
    // acquiring the OpenAL context.
    {
        let Some(host_object) = State::get(&mut env.framework_state)
            .audio_queues
            .get(&in_aq)
        else {
            return;
        };
        if host_object.offline_render.is_some()
            || host_object.al_source.is_none()
            || !is_decodable_queue_format(&host_object.format)
            || host_object.is_running_handler
        {
            return;
        }
    }

    // Collect used buffers and call the user callback so the app can provide
    // new buffers.
    let (state, context) =
        State::get_with_context(&mut env.framework_state, &mut env.openal_manager);

    let host_object = state.audio_queues.get_mut(&in_aq).unwrap();
    let Some(al_source) = host_object.al_source else {
        return;
    };
    if !is_decodable_queue_format(&host_object.format) {
        return;
    }
    if host_object.is_running_handler {
        // Already running, prevent infinite loop from reentrancy
        return;
    }

    host_object.is_running_handler = true;

    let mut buffers_to_reuse = Vec::new();

    unqueue_buffers(al_source, &context, |al_buffer| {
        host_object.al_unused_buffers.push(al_buffer);
        host_object.playback.unqueue();
        let buffer_ref = host_object.buffer_queue.pop_front().unwrap();
        buffers_to_reuse.push(buffer_ref);
    });

    let &mut AudioQueueHostObject {
        callback_proc,
        callback_user_data,
        is_running,
        ..
    } = host_object;

    for buffer_ref in buffers_to_reuse.drain(..) {
        log_dbg!(
            "Recyling buffer {:?} for queue {:?}. Calling callback {:?} with user data {:?}.",
            buffer_ref,
            in_aq,
            callback_proc,
            callback_user_data
        );

        let () = callback_proc.call_from_host(env, (callback_user_data, in_aq, buffer_ref));
    }

    // Push new buffers etc.

    _ = prime_audio_queue(env, in_aq);

    let (state, context) =
        State::get_with_context(&mut env.framework_state, &mut env.openal_manager);

    if is_running != AudioQueueIsRunning::Stopped {
        unsafe {
            let mut al_source_state = 0;
            context.GetSourcei(al_source, al::AL_SOURCE_STATE, &mut al_source_state);
            assert!(context.GetError() == 0);
            // Source probably ran out data and needs restarting
            // TODO: We currently have to do this even when PomeHLE is not
            // lagging, because we're not ensuring OpenAL always has at least
            // one buffer it hasn't processed yet. We need to change our queue
            // handling.
            if al_source_state == al::AL_STOPPED {
                let mut queued = 0;
                context.GetSourcei(al_source, al::AL_BUFFERS_QUEUED, &mut queued);
                assert_eq!(context.GetError(), 0);
                if queued > 0 {
                    if is_running == AudioQueueIsRunning::Running {
                        if let Some(host_object) = state.audio_queues.get_mut(&in_aq) {
                            host_object.timeline_generation =
                                host_object.timeline_generation.wrapping_add(1);
                        }
                    }
                    context.SourcePlay(al_source);
                    assert_eq!(context.GetError(), 0);
                    log_dbg!("Restarted OpenAL source for queue {:?}", in_aq);
                }
            }
        }
    }

    if is_running == AudioQueueIsRunning::Stopping {
        let mut al_source_state = 0;
        unsafe {
            context.GetSourcei(al_source, al::AL_SOURCE_STATE, &mut al_source_state);
            assert!(context.GetError() == 0);
        }

        // If OpenAL still says the source is stopped, it must have run out of
        // data, and therefore it's time to complete the "asynchronous stop".
        if al_source_state == al::AL_STOPPED {
            log_dbg!(
                "OpenAL source stopped for queue {:?}, completing asynchronous stop.",
                in_aq
            );
            finish_stopping_audio_queue(env, in_aq);
        }
    }

    if let Some(host_object) = State::get(&mut env.framework_state)
        .audio_queues
        .get_mut(&in_aq)
    {
        host_object.is_running_handler = false;
    }
}

fn AudioQueuePrime(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    _in_number_of_frames_to_prepare: u32,
    out_number_of_frames_prepared: MutPtr<u32>,
) -> OSStatus {
    return_if_null!(in_aq);

    match prime_audio_queue(env, in_aq) {
        Ok(_) => {
            assert!(out_number_of_frames_prepared.is_null()); // TODO
            0 // success
        }
        Err(_) => {
            log!("Warning: Cannot prime audio queue!");
            kAudioQueueErr_CannotStart
        }
    }
}

/// Record that the queue's running state changed. The listener is not called
/// here: Core Audio delivers property listener callbacks from the audio
/// queue's run loop, so calling it synchronously would run app code inside
/// whatever the app was doing when it started or stopped the queue (e.g. while
/// it is iterating its own player list). `handle_audio_queue` delivers it.
fn notify_aq_is_running(env: &mut Environment, in_aq: AudioQueueRef) {
    let Some(host_object) = State::get(&mut env.framework_state)
        .audio_queues
        .get_mut(&in_aq)
    else {
        return;
    };
    if host_object.aq_is_running_proc.is_some() {
        host_object.pending_is_running_notification = true;
    }
}

/// Deliver a queued `kAudioQueueProperty_IsRunning` notification, if any.
/// A listener removed since the state change is not called, and neither is a
/// queue that no longer exists.
fn deliver_pending_is_running_notification(env: &mut Environment, in_aq: AudioQueueRef) {
    let (in_proc, in_user_data) = {
        let Some(host_object) = State::get(&mut env.framework_state)
            .audio_queues
            .get_mut(&in_aq)
        else {
            return;
        };
        if !host_object.pending_is_running_notification {
            return;
        }
        host_object.pending_is_running_notification = false;
        (
            host_object.aq_is_running_proc,
            host_object.aq_is_running_user_data,
        )
    };

    if let (Some(in_proc), Some(in_user_data)) = (in_proc, in_user_data) {
        <GuestFunction as CallFromHost<(), (MutVoidPtr, Ptr<OpaqueAudioQueue, true>, u32)>>::
        call_from_host(
            &in_proc, env, (in_user_data, in_aq, kAudioQueueProperty_IsRunning)
        );
    }
}

pub fn AudioQueueStart(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    in_device_start_time: ConstPtr<AudioTimeStamp>,
) -> OSStatus {
    return_if_null!(in_aq);

    assert!(in_device_start_time.is_null()); // TODO

    {
        let host_object = State::get(&mut env.framework_state)
            .audio_queues
            .get_mut(&in_aq)
            .unwrap();
        if host_object.offline_render.is_some() {
            if host_object.is_running != AudioQueueIsRunning::Running {
                host_object.is_running = AudioQueueIsRunning::Running;
                notify_aq_is_running(env, in_aq);
            }
            return 0;
        }
    }

    _ = prime_audio_queue(env, in_aq);

    let (state, context) =
        State::get_with_context(&mut env.framework_state, &mut env.openal_manager);

    let host_object = state.audio_queues.get_mut(&in_aq).unwrap();

    let started = host_object.is_running != AudioQueueIsRunning::Running;
    host_object.is_running = AudioQueueIsRunning::Running;

    if is_decodable_queue_format(&host_object.format) {
        if let Some(al_source) = host_object.al_source {
            unsafe {
                let mut source_state = 0;
                context.GetSourcei(al_source, al::AL_SOURCE_STATE, &mut source_state);
                assert_eq!(context.GetError(), 0);
                if source_state != al::AL_PLAYING {
                    context.SourcePlay(al_source);
                    assert_eq!(context.GetError(), 0);
                }
            }
        }
    } else {
        log!(
            "AudioQueueStart: Unsupported format {:?}",
            host_object.format
        );
    }

    if started {
        notify_aq_is_running(env, in_aq);
    }

    0 // success
}

pub fn AudioQueuePause(env: &mut Environment, in_aq: AudioQueueRef) -> OSStatus {
    return_if_null!(in_aq);

    {
        let host_object = State::get(&mut env.framework_state)
            .audio_queues
            .get_mut(&in_aq)
            .unwrap();
        if host_object.offline_render.is_some() {
            host_object.is_running = AudioQueueIsRunning::Stopped;
            return 0;
        }
    }

    let (state, context) =
        State::get_with_context(&mut env.framework_state, &mut env.openal_manager);

    let host_object = state.audio_queues.get_mut(&in_aq).unwrap();
    // FIXME: is this correct? is it notifiable?
    host_object.is_running = AudioQueueIsRunning::Stopped;
    if let Some(al_source) = host_object.al_source {
        unsafe { context.SourcePause(al_source) };
        assert!(unsafe { context.GetError() } == 0);
    }

    0 // success
}

fn finish_stopping_audio_queue(env: &mut Environment, in_aq: AudioQueueRef) {
    // OpenAL stop is not done here because it would be redundant in the case
    // of an asynchronous stop, where the audio queue stopping is triggered by
    // the OpenAL queue stopping.
    AudioQueueReset(env, in_aq);
    let host_object = State::get(&mut env.framework_state)
        .audio_queues
        .get_mut(&in_aq)
        .unwrap();
    // The listener is only told about a change of the property, so stopping a
    // queue that is already stopped (e.g. after AudioQueuePause) must not
    // deliver another notification.
    let stopped = host_object.is_running != AudioQueueIsRunning::Stopped;
    host_object.is_running = AudioQueueIsRunning::Stopped;
    if stopped {
        notify_aq_is_running(env, in_aq);
    }
}

pub fn AudioQueueStop(env: &mut Environment, in_aq: AudioQueueRef, in_immediate: bool) -> OSStatus {
    return_if_null!(in_aq);

    if in_immediate {
        log_dbg!("Performing immediate AudioQueueStop for {:?}.", in_aq);

        let has_al_source = State::get(&mut env.framework_state)
            .audio_queues
            .get(&in_aq)
            .is_some_and(|h| h.al_source.is_some());
        if has_al_source {
            let (state, context) =
                State::get_with_context(&mut env.framework_state, &mut env.openal_manager);

            let host_object = state.audio_queues.get_mut(&in_aq).unwrap();
            if let Some(al_source) = host_object.al_source {
                unsafe { context.SourceStop(al_source) };
                assert!(unsafe { context.GetError() } == 0);
            };
        }

        finish_stopping_audio_queue(env, in_aq);
    } else {
        let state = State::get(&mut env.framework_state);
        let host_object = state.audio_queues.get_mut(&in_aq).unwrap();
        if host_object.is_running != AudioQueueIsRunning::Stopped {
            log_dbg!("Starting asynchronous AudioQueueStop for {:?}.", in_aq);
            host_object.is_running = AudioQueueIsRunning::Stopping;
        } else {
            log_dbg!(
                "Ignoring asynchronous AudioQueueStop for {:?} (already stopped).",
                in_aq
            );
        }
    }

    0 // success
}

fn AudioQueueReset(env: &mut Environment, in_aq: AudioQueueRef) -> OSStatus {
    return_if_null!(in_aq);

    log_dbg!("Resetting queue {:?}.", in_aq);

    let has_al_source = State::get(&mut env.framework_state)
        .audio_queues
        .get(&in_aq)
        .is_some_and(|h| h.al_source.is_some());
    if has_al_source {
        let (state, context) =
            State::get_with_context(&mut env.framework_state, &mut env.openal_manager);
        let host_object = state.audio_queues.get_mut(&in_aq).unwrap();
        if let Some(al_source) = host_object.al_source {
            unsafe {
                let mut al_source_state = 0;
                context.GetSourcei(al_source, al::AL_SOURCE_STATE, &mut al_source_state);
                assert!(context.GetError() == 0);
                if al_source_state != al::AL_STOPPED {
                    // If the source is not already stopped, it must be stopped
                    // in
                    // order to be able to clear its buffer queue. Note that the
                    // audio queue may still be considered "running".
                    context.SourceStop(al_source);
                    assert!(context.GetError() == 0);
                }
            }

            unqueue_buffers(al_source, &context, |al_buffer| {
                host_object.al_unused_buffers.push(al_buffer);
                host_object.buffer_queue.pop_front().unwrap();
            });
        }
    }

    let host_object = State::get(&mut env.framework_state)
        .audio_queues
        .get_mut(&in_aq)
        .unwrap();
    host_object.buffer_queue.clear();
    host_object.enqueued_packet_descs.clear();
    host_object.enqueued_trims.clear();
    host_object.playback.reset();
    host_object.timeline_generation = host_object.timeline_generation.wrapping_add(1);
    if let Some(ref mut offline) = host_object.offline_render {
        offline.pcm_buffer.clear();
        if let Some(ref mut decoder) = offline.decoder {
            decoder.reset();
        }
    }

    0 // success
}

fn AudioQueueFlush(_env: &mut Environment, in_aq: AudioQueueRef) -> OSStatus {
    return_if_null!(in_aq);
    // TODO
    0 // success
}

fn AudioQueueFreeBuffer(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    in_buffer: AudioQueueBufferRef,
) -> OSStatus {
    return_if_null!(in_aq);

    let host_object = State::get(&mut env.framework_state)
        .audio_queues
        .get_mut(&in_aq)
        .unwrap();

    if host_object.buffer_queue.contains(&in_buffer) {
        return kAudioQueueErr_BufferInQueue;
    }

    if let Some(index) = host_object.buffers.iter().position(|x| x == &in_buffer) {
        host_object.buffers.remove(index);

        log_dbg!("Freeing buffer: {:?}", in_buffer);

        let buffer = env.mem.read(in_buffer);
        env.mem.free(buffer.audio_data);
        if !buffer.packet_descriptions.is_null() {
            env.mem.free(buffer.packet_descriptions);
        }
        env.mem.free(in_buffer.cast());

        0 // success
    } else {
        kAudioQueueErr_InvalidBuffer
    }
}

pub fn AudioQueueDispose(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    in_immediate: bool,
) -> OSStatus {
    return_if_null!(in_aq);

    assert!(in_immediate); // TODO

    let mut host_object = State::get(&mut env.framework_state)
        .audio_queues
        .remove(&in_aq)
        .unwrap();
    log_dbg!("Disposing of audio queue {:?}", in_aq);

    env.mem.free(in_aq.cast());
    for timeline in host_object.timelines.keys() {
        env.mem.free(*timeline);
    }

    for buffer_ptr in host_object.buffers {
        let buffer = env.mem.read(buffer_ptr);
        env.mem.free(buffer.audio_data);
        if !buffer.packet_descriptions.is_null() {
            env.mem.free(buffer.packet_descriptions);
        }
        env.mem.free(buffer_ptr.cast());
    }

    if let Some(al_source) = host_object.al_source {
        let context = env
            .framework_state
            .audio_toolbox
            .al_context
            .make_al_context_current(&mut env.openal_manager);
        unsafe {
            context.SourceStop(al_source);
            assert!(context.GetError() == 0);
        }

        unqueue_buffers(al_source, &context, |al_buffer| {
            host_object.al_unused_buffers.push(al_buffer)
        });

        unsafe {
            context.DeleteSources(1, &al_source);
            assert!(context.GetError() == 0);
            if !host_object.al_unused_buffers.is_empty() {
                context.DeleteBuffers(
                    host_object.al_unused_buffers.len().try_into().unwrap(),
                    host_object.al_unused_buffers.as_ptr(),
                );
                assert!(context.GetError() == 0);
            }
        }
    }

    ns_run_loop::remove_audio_queue(env, host_object.run_loop, in_aq);

    0 // success
}

fn append_s16_pcm_to_offline(
    out: &mut VecDeque<u8>,
    pcm_s16_le: &[u8],
    src_channels: u32,
    out_format: &AudioStreamBasicDescription,
) {
    let dst_channels = out_format.channels_per_frame;
    let dst_is_float = (out_format.format_flags & kAudioFormatFlagIsFloat) != 0
        && out_format.bits_per_channel == 32;
    let dst_is_s16 = !dst_is_float && out_format.bits_per_channel == 16;

    if dst_is_s16 && src_channels == dst_channels {
        out.extend(pcm_s16_le.iter().copied());
        return;
    }

    let sample_step = (src_channels.max(1) as usize) * 2;
    for frame in pcm_s16_le.chunks_exact(sample_step) {
        let s0 = i16::from_le_bytes([frame[0], frame[1]]);
        let s1 = if src_channels >= 2 {
            i16::from_le_bytes([frame[2], frame[3]])
        } else {
            s0
        };
        let (l, r) = match (src_channels, dst_channels) {
            (2, 1) => {
                let mono = ((i32::from(s0) + i32::from(s1)) / 2) as i16;
                (mono, mono)
            }
            _ => (s0, s1),
        };
        if dst_is_float {
            let lf = f32::from(l) / 32768.0;
            out.extend(lf.to_le_bytes());
            if dst_channels >= 2 {
                let rf = f32::from(r) / 32768.0;
                out.extend(rf.to_le_bytes());
            }
        } else {
            out.extend(l.to_le_bytes());
            if dst_channels >= 2 {
                out.extend(r.to_le_bytes());
            }
        }
    }
}

fn AudioQueueSetOfflineRenderFormat(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    in_format: ConstVoidPtr,
    _in_layout: ConstVoidPtr,
) -> OSStatus {
    return_if_null!(in_aq);

    let Some(host_object) = State::get(&mut env.framework_state)
        .audio_queues
        .get_mut(&in_aq)
    else {
        return kAudioQueueErr_InvalidBuffer;
    };

    if in_format.is_null() {
        host_object.offline_render = None;
        return 0;
    }

    let out_format: AudioStreamBasicDescription = env.mem.read(in_format.cast());
    let out_is_float = (out_format.format_flags & kAudioFormatFlagIsFloat) != 0;
    let out_supported = out_format.format_id == kAudioFormatLinearPCM
        && (out_format.format_flags & kAudioFormatFlagIsBigEndian) == 0
        && (out_format.format_flags & kAudioFormatFlagIsNonInterleaved) == 0
        && matches!(out_format.channels_per_frame, 1 | 2)
        && ((out_is_float && out_format.bits_per_channel == 32)
            || (!out_is_float && out_format.bits_per_channel == 16));
    if !out_supported {
        log!(
            "AudioQueueSetOfflineRenderFormat({:?}): unsupported output format {:?}",
            in_aq,
            out_format
        );
        return kAudioQueueErr_InvalidOfflineMode;
    }

    let decoder = match host_object.format.format_id {
        kAudioFormatMPEGLayer3 => match FrameDecoder::new_mp3() {
            Some(dec) => Some(dec),
            None => return kAudioQueueErr_InvalidOfflineMode,
        },
        kAudioFormatMPEG4AAC => match FrameDecoder::new_aac(
            host_object.format.sample_rate as u32,
            host_object.format.channels_per_frame,
        ) {
            Some(dec) => Some(dec),
            None => return kAudioQueueErr_InvalidOfflineMode,
        },
        _ if is_supported_audio_format(&host_object.format) => None,
        _ => {
            log!(
                "AudioQueueSetOfflineRenderFormat({:?}): unsupported source format {:?}",
                in_aq,
                host_object.format
            );
            return kAudioQueueErr_InvalidOfflineMode;
        }
    };

    host_object.offline_render = Some(OfflineRenderState {
        output_format: out_format,
        decoder,
        pcm_buffer: VecDeque::new(),
    });
    let out_rate = out_format.sample_rate;
    let out_ch = out_format.channels_per_frame;
    let out_bits = out_format.bits_per_channel;
    log_dbg!(
        "AudioQueueSetOfflineRenderFormat({:?}): enabled offline rendering ({} -> lpcm {} Hz {} ch {}-bit)",
        in_aq,
        debug_fourcc(host_object.format.format_id),
        out_rate,
        out_ch,
        out_bits
    );
    0
}

fn AudioQueueOfflineRender(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    _in_timestamp: ConstVoidPtr,
    io_buffer: AudioQueueBufferRef,
    in_number_frames: u32,
) -> OSStatus {
    return_if_null!(in_aq);
    if io_buffer.is_null() {
        return kAudioQueueErr_InvalidBuffer;
    }

    let out_format = {
        let Some(host_object) = State::get(&mut env.framework_state)
            .audio_queues
            .get(&in_aq)
        else {
            return kAudioQueueErr_InvalidBuffer;
        };
        let Some(ref offline) = host_object.offline_render else {
            return kAudioQueueErr_InvalidOfflineMode;
        };
        offline.output_format
    };

    let mut out_buf = env.mem.read(io_buffer);
    if in_number_frames == 0 {
        out_buf.audio_data_byte_size = 0;
        env.mem.write(io_buffer, out_buf);
        return 0;
    }

    let bytes_per_frame = if out_format.bytes_per_frame != 0 {
        out_format.bytes_per_frame as usize
    } else {
        (out_format.channels_per_frame * (out_format.bits_per_channel / 8)) as usize
    };
    let needed_bytes = (in_number_frames as usize)
        .saturating_mul(bytes_per_frame)
        .min(out_buf.audio_data_bytes_capacity as usize);

    let mut empty_iters = 0u32;
    loop {
        let (in_buf_ref, enqueued_descs, src_format, callback_proc, callback_user_data) = {
            let Some(host_object) = State::get(&mut env.framework_state)
                .audio_queues
                .get_mut(&in_aq)
            else {
                return kAudioQueueErr_InvalidOfflineMode;
            };
            let Some(ref offline) = host_object.offline_render else {
                return kAudioQueueErr_InvalidOfflineMode;
            };
            if offline.pcm_buffer.len() >= needed_bytes {
                break;
            }
            let Some(buf_ref) = host_object.buffer_queue.pop_front() else {
                break;
            };
            let descs = host_object.enqueued_packet_descs.remove(&buf_ref);
            host_object.enqueued_trims.remove(&buf_ref);
            (
                buf_ref,
                descs,
                host_object.format,
                host_object.callback_proc,
                host_object.callback_user_data,
            )
        };

        let in_buf = env.mem.read(in_buf_ref);
        let raw_data = if in_buf.audio_data_byte_size > 0 && !in_buf.audio_data.is_null() {
            env.mem
                .bytes_at(in_buf.audio_data.cast(), in_buf.audio_data_byte_size)
                .to_vec()
        } else {
            Vec::new()
        };

        let packet_descs: Vec<AudioStreamPacketDescription> = if let Some(descs) = enqueued_descs {
            descs
        } else if in_buf.packet_description_count > 0 && !in_buf.packet_descriptions.is_null() {
            let ptr: ConstPtr<AudioStreamPacketDescription> =
                in_buf.packet_descriptions.cast().cast_const();
            (0..in_buf.packet_description_count)
                .map(|i| env.mem.read(ptr + i))
                .collect()
        } else {
            Vec::new()
        };

        let prev_len = {
            let Some(host_object) = State::get(&mut env.framework_state)
                .audio_queues
                .get_mut(&in_aq)
            else {
                return kAudioQueueErr_InvalidOfflineMode;
            };
            let Some(ref mut offline) = host_object.offline_render else {
                return kAudioQueueErr_InvalidOfflineMode;
            };
            let before = offline.pcm_buffer.len();
            if let Some(ref mut decoder) = offline.decoder {
                if !packet_descs.is_empty() {
                    for desc in &packet_descs {
                        let start = desc.mStartOffset.max(0) as usize;
                        let len = desc.mDataByteSize as usize;
                        if let Some(pkt) = raw_data.get(start..start.saturating_add(len)) {
                            if let Some((pcm, _rate, ch)) = decoder.decode_frame(pkt) {
                                append_s16_pcm_to_offline(
                                    &mut offline.pcm_buffer,
                                    pcm,
                                    ch,
                                    &offline.output_format,
                                );
                            }
                        }
                    }
                } else if src_format.format_id == kAudioFormatMPEGLayer3 {
                    let mut pos = 0usize;
                    let mut decoded_any = false;
                    while pos + 4 <= raw_data.len() {
                        if let Some(h) = parse_mp3_frame_header(&raw_data[pos..]) {
                            if h.frame_len >= 4 && pos + h.frame_len <= raw_data.len() {
                                if let Some((pcm, _rate, ch)) =
                                    decoder.decode_frame(&raw_data[pos..pos + h.frame_len])
                                {
                                    append_s16_pcm_to_offline(
                                        &mut offline.pcm_buffer,
                                        pcm,
                                        ch,
                                        &offline.output_format,
                                    );
                                    decoded_any = true;
                                }
                                pos += h.frame_len;
                                continue;
                            }
                        }
                        break;
                    }
                    if !decoded_any && !raw_data.is_empty() {
                        if let Some((pcm, _rate, ch)) = decoder.decode_frame(&raw_data) {
                            append_s16_pcm_to_offline(
                                &mut offline.pcm_buffer,
                                pcm,
                                ch,
                                &offline.output_format,
                            );
                        }
                    }
                } else if !raw_data.is_empty() {
                    if let Some((pcm, _rate, ch)) = decoder.decode_frame(&raw_data) {
                        append_s16_pcm_to_offline(
                            &mut offline.pcm_buffer,
                            pcm,
                            ch,
                            &offline.output_format,
                        );
                    }
                }
            } else if !raw_data.is_empty() && is_supported_audio_format(&src_format) {
                let (al_fmt, _freq, pcm) = decode_buffer(
                    &env.mem,
                    &src_format,
                    in_buf.audio_data.cast(),
                    in_buf.audio_data_byte_size,
                );
                let (src_ch, is_u8) = match al_fmt {
                    al::AL_FORMAT_MONO8 => (1, true),
                    al::AL_FORMAT_STEREO8 => (2, true),
                    al::AL_FORMAT_MONO16 => (1, false),
                    _ => (2, false),
                };
                if is_u8 {
                    let mut s16 = Vec::with_capacity(pcm.len() * 2);
                    for &b in &pcm {
                        let sample = ((i16::from(b)) - 128) << 8;
                        s16.extend_from_slice(&sample.to_le_bytes());
                    }
                    append_s16_pcm_to_offline(
                        &mut offline.pcm_buffer,
                        &s16,
                        src_ch,
                        &offline.output_format,
                    );
                } else {
                    append_s16_pcm_to_offline(
                        &mut offline.pcm_buffer,
                        &pcm,
                        src_ch,
                        &offline.output_format,
                    );
                }
            }
            if offline.pcm_buffer.len() == before {
                empty_iters += 1;
            } else {
                empty_iters = 0;
            }
            before
        };
        let _ = prev_len;

        // Immediately recycle the consumed input buffer to the guest so it can
        // read and enqueue the next compressed packet(s) before our next loop
        // iteration.
        let () = callback_proc.call_from_host(env, (callback_user_data, in_aq, in_buf_ref));

        if empty_iters >= 64 {
            break;
        }
    }

    let to_copy = {
        let Some(host_object) = State::get(&mut env.framework_state)
            .audio_queues
            .get_mut(&in_aq)
        else {
            return kAudioQueueErr_InvalidOfflineMode;
        };
        let Some(ref mut offline) = host_object.offline_render else {
            return kAudioQueueErr_InvalidOfflineMode;
        };
        let n = offline.pcm_buffer.len().min(needed_bytes);
        if n > 0 && !out_buf.audio_data.is_null() {
            let dest = env.mem.bytes_at_mut(out_buf.audio_data.cast(), n as u32);
            for slot in dest.iter_mut() {
                *slot = offline.pcm_buffer.pop_front().unwrap();
            }
        }
        n
    };

    out_buf.audio_data_byte_size = to_copy as u32;
    env.mem.write(io_buffer, out_buf);
    0
}

/// Input queues aren't implemented, so apps see no recording device.
fn AudioQueueNewInput(
    _env: &mut Environment,
    _in_format: ConstVoidPtr,
    _in_callback_proc: GuestFunction,
    _in_user_data: MutVoidPtr,
    _in_callback_run_loop: MutVoidPtr,
    _in_callback_run_loop_mode: MutVoidPtr,
    _in_flags: u32,
    _out_aq: MutPtr<AudioQueueRef>,
) -> OSStatus {
    log!("TODO: AudioQueueNewInput()");
    kAudioQueueErr_InvalidDevice
}

// AudioQueueTimelineRef is an opaque 32-bit guest pointer. Timeline ownership
// belongs to its AudioQueue and disposing a queue disposes every timeline.
fn AudioQueueCreateTimeline(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    out: MutPtr<MutVoidPtr>,
) -> OSStatus {
    if in_aq.is_null()
        || out.is_null()
        || !State::get(&mut env.framework_state)
            .audio_queues
            .contains_key(&in_aq)
    {
        return kAudioQueueErr_InvalidParameter;
    }
    let timeline = env.mem.alloc(1);
    let queue = State::get(&mut env.framework_state)
        .audio_queues
        .get_mut(&in_aq)
        .unwrap();
    queue.timelines.insert(timeline, queue.timeline_generation);
    env.mem.write(out, timeline);
    0
}

fn AudioQueueDisposeTimeline(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    timeline: MutVoidPtr,
) -> OSStatus {
    let Some(queue) = State::get(&mut env.framework_state)
        .audio_queues
        .get_mut(&in_aq)
    else {
        return kAudioQueueErr_InvalidParameter;
    };
    if timeline.is_null() || queue.timelines.remove(&timeline).is_none() {
        return kAudioQueueErr_InvalidParameter;
    }
    env.mem.free(timeline);
    0
}

fn AudioQueueGetCurrentTime(
    env: &mut Environment,
    in_aq: AudioQueueRef,
    timeline: MutVoidPtr,
    out_time: MutPtr<AudioTimeStamp>,
    out_discontinuity: MutPtr<u8>,
) -> OSStatus {
    let (sample_time, discontinuity) = {
        let (state, context) =
            State::get_with_context(&mut env.framework_state, &mut env.openal_manager);
        let Some(queue) = state.audio_queues.get_mut(&in_aq) else {
            return kAudioQueueErr_InvalidParameter;
        };
        let discontinuity = if timeline.is_null() {
            None
        } else {
            let Some(seen) = queue.timelines.get_mut(&timeline) else {
                return kAudioQueueErr_InvalidParameter;
            };
            let changed = *seen != queue.timeline_generation;
            *seen = queue.timeline_generation;
            Some(changed)
        };
        let mut offset = 0;
        let mut all_processed = false;
        if let Some(source) = queue.al_source {
            let mut count = 0;
            let mut processed = 0;
            unsafe {
                // AL_SAMPLE_OFFSET counts from the first buffer still attached.
                context.GetSourcei(source, 0x1025, &mut offset);
                context.GetSourcei(source, al::AL_BUFFERS_QUEUED, &mut count);
                context.GetSourcei(source, al::AL_BUFFERS_PROCESSED, &mut processed);
                if context.GetError() != 0 {
                    return kAudioQueueErr_InvalidDevice;
                }
            }
            // At natural exhaustion OpenAL can reset the offset to zero.
            all_processed = count > 0 && processed == count;
        }
        (
            queue.playback.position(offset, all_processed),
            discontinuity,
        )
    };
    if !out_time.is_null() {
        let host_time = crate::libc::mach::time::mach_absolute_time(env);
        env.mem.write(
            out_time,
            AudioTimeStamp {
                sample_time,
                host_time,
                rate_scalar: 0.0,
                world_clock_type: 0,
                SMPTE_time: crate::frameworks::core_audio_types::SMPTETime {
                    subframes: 0,
                    subframe_divisor: 0,
                    counter: 0,
                    type_: 0,
                    flags: 0,
                    hours: 0,
                    minutes: 0,
                    seconds: 0,
                    frames: 0,
                },
                flags: 3, // sample time and host time valid
                _reserved: 0,
            },
        );
    }
    if let Some(changed) = discontinuity {
        if !out_discontinuity.is_null() {
            env.mem.write(out_discontinuity, u8::from(changed));
        }
    }
    0
}

#[cfg(test)]
mod timeline_tests {
    use super::{kAudioQueueDeviceProperty_SampleRate, property_size, PlaybackClock};

    #[test]
    fn audio_device_sample_rate_property_is_a_guest_float64() {
        assert_eq!(property_size(kAudioQueueDeviceProperty_SampleRate), 8);
    }

    #[test]
    fn reports_real_buffer_progress_and_natural_exhaustion() {
        let mut clock = PlaybackClock::default();
        clock.push(100, 1.0);
        clock.push(200, 1.0);
        assert_eq!(clock.position(50, false), 50.0);
        assert_eq!(clock.position(175, false), 175.0);
        clock.unqueue();
        assert_eq!(clock.position(75, false), 175.0);
        assert_eq!(clock.position(0, true), 300.0);
        clock.unqueue();
        assert_eq!(clock.position(0, false), 300.0);
        clock.reset();
        assert_eq!(clock.position(0, false), 0.0);
    }

    #[test]
    fn compressed_queue_formats_are_decodable_but_not_raw_pcm() {
        use super::{fourcc, is_decodable_queue_format, is_supported_audio_format};
        use crate::frameworks::core_audio_types::{
            kAudioFormatMPEG4AAC, AudioStreamBasicDescription,
        };
        for format_id in [fourcc(b"aac "), kAudioFormatMPEG4AAC] {
            let format = AudioStreamBasicDescription {
                sample_rate: 44100.0,
                format_id,
                format_flags: 0,
                bytes_per_packet: 0,
                frames_per_packet: 1024,
                bytes_per_frame: 0,
                channels_per_frame: 2,
                bits_per_channel: 0,
                _reserved: 0,
            };
            assert!(!is_supported_audio_format(&format));
            assert!(is_decodable_queue_format(&format));
        }
    }

    #[test]
    fn converts_decoded_sample_rate_to_queue_sample_rate() {
        let mut clock = PlaybackClock::default();
        clock.push(100, 2.0);
        assert_eq!(clock.position(25, false), 50.0);
        assert_eq!(clock.position(100, false), 200.0);
        clock.unqueue();
        assert_eq!(clock.position(0, false), 200.0);
    }
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(AudioQueueCreateTimeline(_, _)),
    export_c_func!(AudioQueueDisposeTimeline(_, _)),
    export_c_func!(AudioQueueGetCurrentTime(_, _, _, _)),
    export_c_func!(AudioQueueSetOfflineRenderFormat(_, _, _)),
    export_c_func!(AudioQueueOfflineRender(_, _, _, _)),
    export_c_func!(AudioQueueNewInput(_, _, _, _, _, _, _)),
    export_c_func!(AudioQueueNewOutput(_, _, _, _, _, _, _)),
    export_c_func!(AudioQueueGetParameter(_, _, _)),
    export_c_func!(AudioQueueSetParameter(_, _, _)),
    export_c_func!(AudioQueueAllocateBufferWithPacketDescriptions(_, _, _, _)),
    export_c_func!(AudioQueueAllocateBuffer(_, _, _)),
    export_c_func!(AudioQueueEnqueueBuffer(_, _, _, _)),
    export_c_func!(AudioQueueEnqueueBufferWithParameters(
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _
    )),
    export_c_func!(AudioQueueAddPropertyListener(_, _, _, _)),
    export_c_func!(AudioQueueRemovePropertyListener(_, _, _, _)),
    export_c_func!(AudioQueueGetPropertySize(_, _, _)),
    export_c_func!(AudioQueueGetProperty(_, _, _, _)),
    export_c_func!(AudioQueueSetProperty(_, _, _, _)),
    export_c_func!(AudioQueuePrime(_, _, _)),
    export_c_func!(AudioQueueStart(_, _)),
    export_c_func!(AudioQueuePause(_)),
    export_c_func!(AudioQueueStop(_, _)),
    export_c_func!(AudioQueueReset(_)),
    export_c_func!(AudioQueueFlush(_)),
    export_c_func!(AudioQueueFreeBuffer(_, _)),
    export_c_func!(AudioQueueDispose(_, _)),
];

#[cfg(test)]
mod trim_tests {
    use super::trim_pcm_range;

    #[test]
    fn trim_pcm_range_keeps_expected_frames() {
        // 10 stereo 16-bit frames = 40 bytes; keep frames 2..8 (12 bytes -> 24..)
        assert_eq!(trim_pcm_range(40, 4, 2, 2), (8, 32));
        assert_eq!(trim_pcm_range(40, 4, 0, 448), (0, 0)); // oversized trim empties buffer
        assert_eq!(trim_pcm_range(40, 4, 0, 3), (0, 28));
        assert_eq!(trim_pcm_range(40, 4, 50, 5), (40, 40)); // all trimmed -> empty
        assert_eq!(trim_pcm_range(40, 4, 8, 4), (32, 32)); // exactly consumes tail
        assert_eq!(trim_pcm_range(40, 0, 2, 2), (0, 0)); // no frame width guard
    }
}
