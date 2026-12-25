/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Legacy AudioSession for the virtual stereo output used by RemoteIO.
use crate::frameworks::core_audio_types::fourcc;
use crate::mem64::Mem64;
const PARAM: u32 = (-50i32) as u32;
const SIZE: u32 = fourcc(b"!siz");
const UNKNOWN: u32 = fourcc(b"pty?");

pub(super) struct Session {
    initialization: Option<[u64; 4]>,
    pub(super) active: bool,
    listeners: Vec<(u32, u64, u64)>,
    category: u32,
    mix: u32,
    duck: u32,
    rate: f64,
    duration: f32,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            initialization: None,
            active: true,
            listeners: vec![],
            category: fourcc(b"solo"),
            mix: 0,
            duck: 0,
            rate: 44100.,
            duration: 1024. / 44100.,
        }
    }
}
impl Session {
    pub(super) fn initialize(&mut self, args: [u64; 4]) -> u32 {
        if self.initialization.is_some() {
            return fourcc(b"init");
        }
        self.initialization = Some(args);
        0
    }
    pub(super) fn listen(&mut self, id: u32, callback: u64, data: u64) -> u32 {
        if callback == 0 {
            return PARAM;
        }
        let entry = (id, callback, data);
        if !self.listeners.contains(&entry) {
            self.listeners.push(entry);
        }
        0
    }
    pub(super) fn remove(&mut self, id: u32, callback: u64, data: Option<u64>) {
        self.listeners
            .retain(|&(p, c, d)| p != id || c != callback || data.is_some_and(|v| v != d));
    }
    pub(super) fn get(&self, mem: &mut Mem64, id: u32, size: u64, out: u64) -> u32 {
        let Some(capacity) = mem.read_u32(size) else {
            return PARAM;
        };
        let (value, n) = match &id.to_be_bytes() {
            b"acat" => (self.category as u64, 4),
            b"cmix" => (self.mix as u64, 4),
            b"duck" => (self.duck as u64, 4),
            b"othr" | b"aiav" => (0, 4),
            b"choc" => (2, 4),
            b"hwsr" | b"chsr" => (self.rate.to_bits(), 8),
            b"iobd" | b"chbd" => (self.duration.to_bits() as u64, 4),
            _ => return UNKNOWN,
        };
        if capacity < n {
            return SIZE;
        }
        if out == 0
            || mem
                .write_bytes(out, &value.to_le_bytes()[..n as usize])
                .is_none()
            || mem.write_u32(size, n).is_none()
        {
            return PARAM;
        }
        0
    }
    pub(super) fn set(&mut self, mem: &Mem64, id: u32, size: u32, ptr: u64) -> u32 {
        if ptr == 0 {
            return PARAM;
        }
        if id == fourcc(b"hwsr") {
            if size != 8 {
                return SIZE;
            }
            let Some(rate) = mem.read_u64(ptr).map(f64::from_bits) else {
                return PARAM;
            };
            if !rate.is_finite() || rate <= 0.0 {
                return PARAM;
            }
            self.rate = rate;
            return 0;
        }
        if size != 4 {
            return SIZE;
        }
        let Some(value) = mem.read_u32(ptr) else {
            return PARAM;
        };
        match &id.to_be_bytes() {
            b"acat" => self.category = value,
            b"cmix" => self.mix = value,
            b"duck" => self.duck = value,
            b"iobd" => {
                let d = f32::from_bits(value);
                if !d.is_finite() || d <= 0.0 {
                    return PARAM;
                }
                self.duration = d;
            }
            _ => return UNKNOWN,
        }
        0
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_session_properties_and_listeners() {
        let mut s = Session::default();
        assert_eq!(s.initialize([0; 4]), 0);
        assert_eq!(s.initialize([0; 4]), fourcc(b"init"));
        let mut m = Mem64::new();
        let p = 0x1_0000_0000;
        m.map_zeroed_range(p, 4096).unwrap();
        m.write_u64(p + 8, 48000f64.to_bits()).unwrap();
        assert_eq!(s.set(&m, fourcc(b"hwsr"), 8, p + 8), 0);
        m.write_u32(p, 4).unwrap();
        assert_eq!(s.get(&mut m, fourcc(b"chsr"), p, p + 16), SIZE);
        assert_eq!(m.read_u64(p + 16), Some(0));
        m.write_u32(p, 8).unwrap();
        assert_eq!(s.get(&mut m, fourcc(b"chsr"), p, p + 16), 0);
        assert_eq!(m.read_u64(p + 16), Some(48000f64.to_bits()));
        assert_eq!(s.get(&mut m, fourcc(b"acat"), p, p + 16), 0);
        assert_eq!(m.read_u32(p), Some(4));
        assert_eq!(m.read_u32(p + 16), Some(fourcc(b"solo")));
        assert_eq!(s.get(&mut m, 0, p, p + 16), UNKNOWN);
        let id = fourcc(b"roch");
        assert_eq!(s.listen(id, p, 1), 0);
        assert_eq!(s.listen(id, p, 2), 0);
        s.remove(id, p, Some(1));
        assert_eq!(s.listeners, [(id, p, 2)]);
        s.remove(id, p, None);
        assert!(s.listeners.is_empty());
    }
}
