import { useEffect, useState } from 'react';
import { Copy, Radio, Smartphone, Square, X } from 'lucide-react';
import { QRCodeSVG } from 'qrcode.react';
import { command, desktop } from './bridge';

type PhoneStatus = { running: boolean; urls: string[]; clients: number; sampleRate: number; channels: number; message: string };
const initial: PhoneStatus = { running: false, urls: [], clients: 0, sampleRate: 0, channels: 0, message: '' };

export default function PhoneSpeakerView({ onBusy }: { onBusy: (value: boolean) => void }) {
  const [status, setStatus] = useState(initial);
  const [selectedUrl, setSelectedUrl] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [copied, setCopied] = useState(false);
  const url = status.urls.includes(selectedUrl) ? selectedUrl : status.urls[0] || '';
  useEffect(() => {
    if (!desktop) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      try { const value = await command<PhoneStatus>('get_phone_speaker_status'); if (!disposed) setStatus(value); }
      catch (e) { if (!disposed) setError(String(e)); }
      if (!disposed) timer = setTimeout(poll, 1000);
    };
    void poll();
    return () => { disposed = true; clearTimeout(timer); };
  }, []);
  useEffect(() => { setCopied(false); }, [url]);
  const toggle = async () => {
    setBusy(true); onBusy(true); setError('');
    try {
      if (status.running) { await command('stop_phone_speaker'); setStatus(initial); }
      else setStatus(await command<PhoneStatus>('start_phone_speaker'));
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); onBusy(false); }
  };
  const copy = async () => {
    try { await navigator.clipboard.writeText(url); setCopied(true); }
    catch { setError('复制失败，请手动复制接收地址'); }
  };
  return <>
    <div className="mode-layout">
      <header><div className="header-title"><h1>手机音箱</h1><span className="preview-notice">局域网试用</span></div></header>
      <section className="workspace">
        <div className="display-card phone-speaker-display">
          <div className="phone-speaker-content">
            {status.running && url ? <><div className="phone-speaker-qr"><QRCodeSVG value={url} size={220} level="M" marginSize={3} title="iPhone 接收网页" /></div><h2>用 iPhone 扫码播放</h2><p>在 Safari 中打开，点击「开始播放」</p><div className={`state-line ${status.clients ? 'is-live' : ''}`}><i />{status.clients ? `${status.clients} 台手机已连接` : '等待手机连接'}</div></> : <><div className="phone-speaker-symbol"><Smartphone size={52} strokeWidth={1.3} /></div><h2>让手机播放电脑声音</h2><p>开启发送后，扫描二维码开始接收</p></>}
          </div>
        </div>
        <aside className="details-panel"><div className="inspector-content">
          <section className="inspector-card"><h3 className="card-heading status-heading"><span>电脑声音</span><span className={`heading-state ${status.running ? 'is-live' : ''}`}><i />{status.running ? '发送中' : '未开启'}</span></h3><div className="card-body"><button className="secondary-button" disabled={!desktop || busy} onClick={toggle}>{status.running ? <Square size={15} /> : <Radio size={15} />}{busy ? '正在处理…' : status.running ? '停止发送声音' : '开始发送声音'}</button></div></section>
          <section className="inspector-card"><h3 className="card-heading">连接状态</h3><div className="card-body metrics"><div className="info-row"><span>接收设备</span><strong>{status.clients} 台</strong></div><div className="info-row"><span>声音来源</span><strong>默认播放设备</strong></div><div className="info-row"><span>采样率</span><strong>{status.sampleRate ? `${status.sampleRate / 1000} kHz` : ''}</strong></div><div className="info-row"><span>传输方式</span><strong>局域网</strong></div></div></section>
          {status.running && url && <section className="inspector-card"><h3 className="card-heading">接收地址</h3><div className="card-body phone-speaker-address">{status.urls.length > 1 && <select className="text-input" aria-label="网络地址" value={url} onChange={e => setSelectedUrl(e.target.value)}>{status.urls.map(item => <option key={item} value={item}>{new URL(item).hostname}</option>)}</select>}<input className="text-input" aria-label="接收地址" readOnly value={url} onFocus={e => e.currentTarget.select()} /><button className="text-button" onClick={copy}><Copy size={14} />{copied ? '已复制' : '复制地址'}</button></div></section>}
          <section className="inspector-card"><h3 className="card-heading">连接帮助</h3><div className="card-body phone-speaker-help"><p>电脑和 iPhone 连接同一 Wi-Fi。扫码后在 Safari 中打开，点击开始播放。</p><p>请在 Safari 中开始播放并保留标签页。使用低延迟实时播放，支持后台和锁屏收听。</p><p>电脑仍会通过默认播放设备出声。更换输出设备后，请停止并重新开启发送。</p><p>无法打开时，检查 Windows 防火墙是否允许此应用在专用网络通过 TCP 和 UDP 通信；多网卡可切换接收地址。</p></div></section>
        </div></aside>
      </section>
    </div>
    <footer><div><span className={status.running ? 'signal-dot' : 'idle-dot'} />{status.message || '准备将电脑声音发送到手机'}</div><span className="footer-note"><Smartphone size={14} />手机音箱</span></footer>
    {error && <div role="alert" className="error-toast"><span>{error}</span><button className="icon-button" title="关闭提示" onClick={() => setError('')}><X size={15} /></button></div>}
  </>;
}
