//! LAN-only system-audio sender and self-contained iPhone browser receiver.
use std::{
    io::{Read, Write}, net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{atomic::{AtomicBool, Ordering}, mpsc::{self, SyncSender}, Arc, Mutex},
    thread::{self, JoinHandle}, time::{Duration, Instant},
};
use serde::Serialize;
use tauri::{Manager, State};
use windows::{core::GUID, Win32::{
    Media::Audio::{eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, WAVEFORMATEXTENSIBLE, AUDCLNT_BUFFERFLAGS_SILENT,
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK},
    System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
        CLSCTX_ALL, COINIT_MULTITHREADED},
}};

const RECEIVER: &str = include_str!("../../web/phone-speaker.html");

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneSpeakerStatus {
    running: bool,
    urls: Vec<String>,
    clients: usize,
    sample_rate: u32,
    channels: u16,
    message: String,
}

pub struct Session {
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<PhoneSpeakerStatus>>,
    workers: Vec<JoinHandle<()>>,
    rtc: Arc<crate::rtc_audio::Hub>,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.rtc.stop();
        for worker in self.workers.drain(..) { let _ = worker.join(); }
    }
}
#[derive(Default)]
pub struct PhoneSpeakerState(Mutex<Option<Session>>);

pub fn stop(state: &PhoneSpeakerState) {
    let session = state.0.lock().unwrap().take();
    drop(session);
}

#[tauri::command]
pub fn get_phone_speaker_status(state: State<PhoneSpeakerState>) -> PhoneSpeakerStatus {
    state.0.lock().unwrap().as_ref().map(|s| {
        let mut status = s.status.lock().unwrap().clone();
        status.clients = s.rtc.clients();
        if status.running && status.clients > 0 { status.message = "手机已连接，正在发送声音".into(); }
        status
    }).unwrap_or_default()
}

#[tauri::command]
pub async fn stop_phone_speaker(app: tauri::AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || stop(&app.state::<PhoneSpeakerState>()))
        .await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn start_phone_speaker(app: tauri::AppHandle) -> Result<PhoneSpeakerStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<PhoneSpeakerState>();
        let mut session = state.0.lock().unwrap();
        if let Some(existing) = session.as_ref() {
            let status = existing.status.lock().unwrap().clone();
            if status.running { return Ok(status); }
        }
        session.take();
        let mut addresses: Vec<Ipv4Addr> = if_addrs::get_if_addrs().map_err(|e| e.to_string())?
            .into_iter().filter_map(|i| match i.ip() {
                // Proxy TUN adapters (such as Meta) often use 198.18.0.0/15.
                // These benchmark addresses are not usable by a phone on the LAN.
                std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified()
                    && !(ip.octets()[0] == 198 && matches!(ip.octets()[1], 18 | 19)) => Some(ip),
                _ => None,
            }).collect();
        addresses.sort(); addresses.dedup();
        if addresses.is_empty() { return Err("未找到局域网地址，请先连接与手机相同的 Wi-Fi".into()); }
        // Prefer the interface used by the default IPv4 route; keep alternatives selectable.
        if let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0") {
            if socket.connect("192.0.2.1:80").is_ok() {
                if let Ok(local) = socket.local_addr() { addresses.sort_by_key(|ip| std::net::IpAddr::V4(*ip) != local.ip()); }
            }
        }
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(|e| format!("无法启动接收网页：{e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let token = uuid::Uuid::new_v4().simple().to_string();
        let urls = addresses.iter().map(|ip| format!("http://{ip}:{port}/?key={token}")).collect();
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(PhoneSpeakerStatus { urls, message: "正在启动声音捕获".into(), ..Default::default() }));
        let encoder_path = crate::runtime(&app)?.join("libopus-0.dll");
        let rtc = crate::rtc_audio::Hub::new();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (capture_stop, capture_status) = (stop.clone(), status.clone());
        let capture_rtc = rtc.clone();
        let capture = thread::spawn(move || {
            if let Err(error) = capture_audio(&capture_stop, &capture_status, ready_tx, &encoder_path, &capture_rtc) {
                let mut status = capture_status.lock().unwrap();
                status.running = false; status.message = error;
                capture_stop.store(true, Ordering::SeqCst);
                capture_rtc.stop();
            }
        });
        let format = ready_rx.recv_timeout(Duration::from_secs(8));
        match format {
            Ok(Ok(_)) if !stop.load(Ordering::SeqCst) => {}
            result => {
                stop.store(true, Ordering::SeqCst);
                rtc.stop();
                // Do not block the caller if the audio driver has stalled during initialization.
                drop(capture);
                return Err(match result { Ok(Err(e)) => e, _ => "启动电脑声音捕获超时".into() });
            }
        }
        let (server_stop, server_status) = (stop.clone(), status.clone());
        let server_rtc = rtc.clone();
        let server = thread::spawn(move || {
            while !server_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let (stop, token) = (server_stop.clone(), token.clone());
                        // Limit open handlers, including clients stalled during the handshake.
                        static HANDLERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                        if HANDLERS.fetch_add(1, Ordering::SeqCst) >= 8 { HANDLERS.fetch_sub(1, Ordering::SeqCst); continue; }
                        let rtc = server_rtc.clone();
                        thread::spawn(move || {
                            let _ = serve(stream, &token, &stop, &rtc);
                            HANDLERS.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(50)),
                    Err(e) => {
                        let mut status = server_status.lock().unwrap();
                        status.running = false; status.message = format!("接收网页服务已停止：{e}");
                        server_stop.store(true, Ordering::SeqCst);
                        server_rtc.stop();
                    }
                }
            }
        });
        let snapshot = status.lock().unwrap().clone();
        *session = Some(Session { stop, status, workers: vec![capture, server], rtc });
        Ok(snapshot)
    }).await.map_err(|e| e.to_string())?
}

fn serve(mut stream: TcpStream, token: &str, stop: &AtomicBool, rtc: &Arc<crate::rtc_audio::Hub>) -> Result<(), String> {
    stream.set_read_timeout(Some(Duration::from_secs(3))).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(Duration::from_millis(500))).map_err(|e| e.to_string())?;
    stream.set_nodelay(true).map_err(|e| e.to_string())?;
    // Serve the receiver page and authenticated WebRTC signaling only.
    let started = Instant::now();
    let mut request = Vec::new();
    loop {
        if stop.load(Ordering::SeqCst) || started.elapsed() > Duration::from_secs(4) { return Err("请求超时".into()); }
        let mut byte = [0]; stream.read_exact(&mut byte).map_err(|e| e.to_string())?; request.push(byte[0]);
        if request.ends_with(b"\r\n\r\n") { break; }
        if request.len() > 8192 { return Err("请求过长".into()); }
    }
    let request = std::str::from_utf8(&request).map_err(|e| e.to_string())?;
    let mut first_line = request.lines().next().unwrap_or("").split_whitespace();
    let method = first_line.next().unwrap_or("");
    let path = first_line.next().unwrap_or("");
    if method == "POST" && path == format!("/offer?key={token}") {
        let headers: Vec<_> = request.lines().skip(1).filter_map(|line| line.split_once(':')).collect();
        let length = headers.iter().filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .map(|(_, value)| value.trim().parse::<usize>()).collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
        if length.len() != 1 || length[0] > 65536 { return Err("音频连接请求过大或长度无效".into()); }
        let host = headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("host")).map(|(_, value)| value.trim());
        let origin = headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("origin")).map(|(_, value)| value.trim());
        if origin.is_some_and(|origin| host.is_none_or(|host| origin != format!("http://{host}"))) { return Err("音频连接来源无效".into()); }
        let mut body = vec![0u8; length[0]];
        stream.read_exact(&mut body).map_err(|e| e.to_string())?;
        let result = serde_json::from_slice(&body).map_err(|e| e.to_string())
            .and_then(|offer| tauri::async_runtime::block_on(rtc.answer(offer)));
        let (code, body) = match result {
            Ok(answer) => ("200 OK", answer),
            Err(error) => ("400 Bad Request", serde_json::json!({"error":error}).to_string()),
        };
        return write!(stream, "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}", body.len()).map_err(|e| e.to_string());
    }
    if method != "GET" { return Err("不支持的请求".into()); }
    let authorized = path == format!("/?key={token}");
    let body = if authorized { RECEIVER } else { "链接已失效，请重新扫描电脑上的二维码。" };
    let code = if authorized { "200 OK" } else { "403 Forbidden" };
    write!(stream, "HTTP/1.1 {code}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; media-src 'self' blob:; base-uri 'none'; frame-ancestors 'none'\r\nConnection: close\r\n\r\n{body}", body.len()).map_err(|e| e.to_string())
}

fn publish_audio(opus: &mut crate::opus_audio::Encoder, samples: &[f32], rtc: &crate::rtc_audio::Hub) -> Result<(), String> {
    for packet in opus.encode(samples)? { rtc.publish(packet); }
    Ok(())
}

struct ComApartment;
impl Drop for ComApartment { fn drop(&mut self) { unsafe { CoUninitialize(); } } }
struct AudioClient(IAudioClient);
impl Drop for AudioClient { fn drop(&mut self) { unsafe { let _ = self.0.Stop(); } } }

fn capture_audio(stop: &AtomicBool, status: &Mutex<PhoneSpeakerStatus>, ready: SyncSender<Result<(u32, u16), String>>, encoder_path: &std::path::Path, rtc: &crate::rtc_audio::Hub) -> Result<(), String> {
    let result: Result<(), String> = (|| unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().map_err(|e| e.to_string())?;
        let _apartment = ComApartment;
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).map_err(|e| format!("无法读取默认播放设备：{e}"))?;
        let audio = AudioClient(device.Activate::<IAudioClient>(CLSCTX_ALL, None).map_err(|e| e.to_string())?);
        let format = audio.0.GetMixFormat().map_err(|e| e.to_string())?;
        let wave = std::ptr::read_unaligned(format);
        let mut tag = wave.wFormatTag;
        if tag == 0xfffe && wave.cbSize >= 22 {
            let extended = std::ptr::read_unaligned(format as *const WAVEFORMATEXTENSIBLE);
            let sub_format: GUID = extended.SubFormat;
            tag = if sub_format == GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71) { 3 }
                else if sub_format == GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71) { 1 } else { 0 };
        }
        let (rate, input_channels, bits, block) = (wave.nSamplesPerSec, wave.nChannels as usize, wave.wBitsPerSample as usize, wave.nBlockAlign as usize);
        let valid = (8000..=96000).contains(&rate) && (1..=8).contains(&input_channels)
            && ((tag == 3 && bits == 32) || (tag == 1 && matches!(bits, 8 | 16 | 24 | 32))) && block >= input_channels * (bits / 8);
        if !valid { CoTaskMemFree(Some(format.cast())); return Err("默认播放设备格式暂不支持，请将 Windows 输出格式设为 44.1/48kHz".into()); }
        let initialized = audio.0.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 1_000_000, 0, format, None);
        CoTaskMemFree(Some(format.cast()));
        initialized.map_err(|e| format!("无法捕获电脑声音：{e}"))?;
        let capture: IAudioCaptureClient = audio.0.GetService().map_err(|e| e.to_string())?;
        audio.0.Start().map_err(|e| e.to_string())?;
        let channels = 2;
        let mut opus = crate::opus_audio::Encoder::new(encoder_path, rate)?;
        let silence = vec![0.0; (rate / 50) as usize * channels];
        let mut last_packet = Instant::now();
        if stop.load(Ordering::SeqCst) { return Ok(()); }
        {
            let mut status = status.lock().unwrap();
            status.running = true; status.sample_rate = 48000; status.channels = channels as u16;
            status.message = "等待手机打开接收网页".into();
        }
        let _ = ready.send(Ok((48000, channels as u16)));
        while !stop.load(Ordering::SeqCst) {
            while capture.GetNextPacketSize().map_err(|e| format!("播放设备已变化，请停止后重新开启：{e}"))? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None).map_err(|e| e.to_string())?;
                let mut packet = Vec::with_capacity(frames as usize * channels);
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                for frame in 0..frames as usize {
                    for channel in 0..channels {
                        let value = if silent { 0.0 } else {
                            let p = data.add(frame * block + channel.min(input_channels - 1) * bits / 8);
                            if tag == 3 { std::ptr::read_unaligned(p.cast::<f32>()) } else {
                                match bits {
                                    8 => (*p as f32 - 128.0) / 128.0,
                                    16 => std::ptr::read_unaligned(p.cast::<i16>()) as f32 / 32768.0,
                                    24 => { let v = ((*p as i32) | ((*p.add(1) as i32) << 8) | ((*p.add(2) as i32) << 16)) << 8 >> 8; v as f32 / 8388608.0 },
                                    _ => std::ptr::read_unaligned(p.cast::<i32>()) as f32 / 2147483648.0,
                                }
                            }
                        };
                        packet.push(if value.is_finite() { value.clamp(-1.0, 1.0) } else { 0.0 });
                    }
                }
                capture.ReleaseBuffer(frames).map_err(|e| e.to_string())?;
                publish_audio(&mut opus, &packet, rtc)?;
                last_packet = Instant::now();
            }
            // WASAPI may emit no packets while the computer is quiet. Keep the native
            // player stream alive with encoded silence, including while the phone is locked.
            if last_packet.elapsed() >= Duration::from_millis(20) {
                publish_audio(&mut opus, &silence, rtc)?;
                // Advance the sample clock instead of accumulating scheduler drift.
                last_packet += Duration::from_millis(20);
                if last_packet.elapsed() > Duration::from_millis(100) { last_packet = Instant::now(); }
            }
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    })();
    if let Err(error) = &result {
        let _ = ready.try_send(Err(error.clone()));
        status.lock().unwrap().message = error.clone();
    }
    result
}
