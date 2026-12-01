//! Native WebRTC/Opus delivery; the phone's media engine owns background playback.
use std::{sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}, time::Duration};
use webrtc::{
    api::{APIBuilder, media_engine::{MediaEngine, MIME_TYPE_OPUS}, interceptor_registry::register_default_interceptors},
    media::Sample,
    peer_connection::{configuration::RTCConfiguration, peer_connection_state::RTCPeerConnectionState,
        sdp::session_description::RTCSessionDescription, RTCPeerConnection},
    rtp_transceiver::rtp_codec::RTCRtpCodecCapability,
    track::track_local::{TrackLocal, track_local_static_sample::TrackLocalStaticSample},
};

struct Peer { pc: Arc<RTCPeerConnection>, track: Arc<TrackLocalStaticSample> }
pub struct Hub {
    peers: Mutex<Vec<Peer>>,
    stopped: AtomicBool,
    sender: tokio::sync::mpsc::Sender<Vec<u8>>,
}
impl Hub {
    pub fn new() -> Arc<Self> {
        let (sender, mut receiver) = tokio::sync::mpsc::channel::<Vec<u8>>(5);
        let hub = Arc::new(Self { peers: Mutex::new(Vec::new()), stopped: AtomicBool::new(false), sender });
        let weak = Arc::downgrade(&hub);
        tauri::async_runtime::spawn(async move {
            while let Some(packet) = receiver.recv().await {
                let Some(hub) = weak.upgrade() else { break; };
                if hub.stopped.load(Ordering::SeqCst) { break; }
                let tracks: Vec<_> = hub.peers.lock().unwrap().iter()
                    .filter(|p| p.pc.connection_state() == RTCPeerConnectionState::Connected)
                    .map(|p| p.track.clone()).collect();
                let sample = Sample { data: packet.into(), duration: Duration::from_millis(20), ..Default::default() };
                for track in tracks {
                    let _ = tokio::time::timeout(Duration::from_millis(15), track.write_sample(&sample)).await;
                }
            }
        });
        hub
    }
    pub fn publish(&self, packet: Vec<u8>) {
        if !self.stopped.load(Ordering::SeqCst) { let _ = self.sender.try_send(packet); }
    }
    pub fn clients(&self) -> usize {
        self.peers.lock().unwrap().iter().filter(|p| p.pc.connection_state() == RTCPeerConnectionState::Connected).count()
    }
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let peers = std::mem::take(&mut *self.peers.lock().unwrap());
        tauri::async_runtime::spawn(async move { for peer in peers { let _ = peer.pc.close().await; } });
    }
    pub async fn answer(self: &Arc<Self>, offer: RTCSessionDescription) -> Result<String, String> {
        if self.stopped.load(Ordering::SeqCst) { return Err("声音发送已停止".into()); }
        let expired: Vec<_> = {
            let mut peers = self.peers.lock().unwrap();
            let mut expired = Vec::new();
            let mut i = 0;
            while i < peers.len() {
                if matches!(peers[i].pc.connection_state(), RTCPeerConnectionState::Closed | RTCPeerConnectionState::Failed | RTCPeerConnectionState::Disconnected) {
                    expired.push(peers.remove(i));
                } else { i += 1; }
            }
            if peers.len() >= 4 { return Err("接收设备过多，请先停止其他手机播放".into()); }
            expired
        };
        for peer in expired { let _ = peer.pc.close().await; }
        let mut media = MediaEngine::default();
        media.register_default_codecs().map_err(|e| e.to_string())?;
        let registry = register_default_interceptors(webrtc::interceptor::registry::Registry::new(), &mut media).map_err(|e| e.to_string())?;
        let api = APIBuilder::new().with_media_engine(media).with_interceptor_registry(registry).build();
        let pc = Arc::new(api.new_peer_connection(RTCConfiguration::default()).await.map_err(|e| e.to_string())?);
        let track = Arc::new(TrackLocalStaticSample::new(RTCRtpCodecCapability {
            mime_type: MIME_TYPE_OPUS.to_owned(), clock_rate: 48000, channels: 2,
            sdp_fmtp_line: "minptime=10;useinbandfec=1;stereo=1".into(), ..Default::default()
        }, "audio".into(), "phone-speaker".into()));
        let negotiated = async {
            let sender = pc.add_track(track.clone() as Arc<dyn TrackLocal + Send + Sync>).await.map_err(|e| e.to_string())?;
            tauri::async_runtime::spawn(async move { let mut buffer = vec![0u8; 1500]; while sender.read(&mut buffer).await.is_ok() {} });
            pc.set_remote_description(offer).await.map_err(|e| e.to_string())?;
            let answer = pc.create_answer(None).await.map_err(|e| e.to_string())?;
            let mut gathering = pc.gathering_complete_promise().await;
            pc.set_local_description(answer).await.map_err(|e| e.to_string())?;
            gathering.recv().await;
            let answer = pc.local_description().await.ok_or("无法生成音频连接信息")?;
            serde_json::to_string(&answer).map_err(|e| e.to_string())
        };
        let result = tokio::time::timeout(Duration::from_secs(10), negotiated).await;
        let answer = match result { Ok(Ok(answer)) => answer, result => {
            let _ = pc.close().await;
            return Err(match result { Ok(Err(e)) => e, _ => "音频连接协商超时".into() });
        }};
        // Check again under the membership lock so stopping cannot leave a new orphan peer.
        let accepted = {
            let mut peers = self.peers.lock().unwrap();
            if self.stopped.load(Ordering::SeqCst) || peers.len() >= 4 { false }
            else { peers.push(Peer { pc: pc.clone(), track }); true }
        };
        if !accepted { let _ = pc.close().await; return Err("声音发送已停止或接收设备过多".into()); }
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(15)).await;
            if pc.connection_state() != RTCPeerConnectionState::Connected { let _ = pc.close().await; }
        });
        Ok(answer)
    }
}
