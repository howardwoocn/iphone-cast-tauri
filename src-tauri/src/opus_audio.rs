//! Resample captured stereo PCM to 48kHz and encode 20ms Opus frames.
use std::{ffi::c_void, path::Path};
use libloading::os::windows::Library;
type Create = unsafe extern "C" fn(i32, i32, i32, *mut i32) -> *mut c_void;
type Encode = unsafe extern "C" fn(*mut c_void, *const f32, i32, *mut u8, i32) -> i32;
type Destroy = unsafe extern "C" fn(*mut c_void);
type Control = unsafe extern "C" fn(*mut c_void, i32, ...) -> i32;
pub struct Encoder {
    _library: Library, handle: *mut c_void, encode: Encode, destroy: Destroy,
    input: Vec<f32>, pending: Vec<f32>, position: f64, step: f64,
}
impl Encoder {
    pub fn new(path: &Path, rate: u32) -> Result<Self, String> {
        unsafe {
            let library = Library::load_with_flags(path, 8).map_err(|e| format!("无法加载 Opus 编码器：{e}"))?;
            let create = *library.get::<Create>(b"opus_encoder_create\0").map_err(|e| e.to_string())?;
            let encode = *library.get::<Encode>(b"opus_encode_float\0").map_err(|e| e.to_string())?;
            let destroy = *library.get::<Destroy>(b"opus_encoder_destroy\0").map_err(|e| e.to_string())?;
            let ctl = *library.get::<Control>(b"opus_encoder_ctl\0").map_err(|e| e.to_string())?;
            let mut error = 0;
            let handle = create(48000, 2, 2049, &mut error);
            if handle.is_null() || error != 0 { return Err(format!("无法初始化 Opus：{error}")); }
            let encoder = Self { _library: library, handle, encode, destroy, input: Vec::new(), pending: Vec::new(), position: 0.0, step: rate as f64 / 48000.0 };
            for (request, value) in [(4002, 128000i32), (4010, 5), (4012, 1), (4014, 5)] {
                if ctl(handle, request, value) != 0 { return Err("无法配置 Opus".into()); }
            }
            Ok(encoder)
        }
    }
    pub fn encode(&mut self, samples: &[f32]) -> Result<Vec<Vec<u8>>, String> {
        if self.step == 1.0 {
            self.pending.extend_from_slice(samples);
        } else {
            self.input.extend_from_slice(samples);
            let frames = self.input.len() / 2;
            while (self.position.floor() as usize) + 1 < frames {
                let index = self.position.floor() as usize;
                let fraction = (self.position - index as f64) as f32;
                for c in 0..2 {
                    let a = self.input[index * 2 + c]; let b = self.input[(index + 1) * 2 + c];
                    self.pending.push(a + (b - a) * fraction);
                }
                self.position += self.step;
            }
            let consumed = (self.position.floor() as usize).min(frames);
            self.input.drain(..consumed * 2); self.position -= consumed as f64;
        }
        let mut packets = Vec::new();
        while self.pending.len() >= 1920 {
            let mut packet = vec![0u8; 1500];
            let bytes = unsafe { (self.encode)(self.handle, self.pending.as_ptr(), 960, packet.as_mut_ptr(), packet.len() as i32) };
            if bytes < 0 { return Err(format!("Opus 编码失败：{bytes}")); }
            packet.truncate(bytes as usize); packets.push(packet); self.pending.drain(..1920);
        }
        Ok(packets)
    }
}
impl Drop for Encoder { fn drop(&mut self) { unsafe { (self.destroy)(self.handle); } } }
