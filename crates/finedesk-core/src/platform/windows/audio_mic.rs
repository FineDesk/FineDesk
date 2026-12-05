use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, DEVICE_STATE_ACTIVE,
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture, eConsole,
    eRender,
};
use windows::Win32::Media::KernelStreaming::{
    KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE,
};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};

pub const MIC_WIRE_SAMPLE_RATE: u32 = 48_000;
pub const MIC_WIRE_CHANNELS: u16 = 1;
/// 20ms of 48kHz mono 16-bit PCM = 960 samples = 1920 bytes
pub const MIC_FRAME_SAMPLES: usize = 960;
pub const MIC_FRAME_BYTES: usize = MIC_FRAME_SAMPLES * 2;
pub const VBCABLE_OFFICIAL_ZIP_URL: &str =
    "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip";
pub const VBCABLE_OFFICIAL_PAGE_URL: &str = "https://vb-audio.com/Cable/";

const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioEnvironmentStatus {
    pub default_playback_name: Option<String>,
    /// Populated if default playback is hijacked by another remote-desktop virtual speaker
    /// (e.g. `ToDesk Virtual Audio`) which often swallows Sunshine loopback audio when idle.
    pub playback_hijacked_by: Option<String>,
    pub default_capture_name: Option<String>,
    /// Present when a virtual loopback render endpoint (e.g. `CABLE Input (VB-Audio Virtual Cable)`) is active.
    pub virtual_mic_render_name: Option<String>,
    /// Present when the paired virtual microphone capture endpoint (e.g. `CABLE Output (VB-Audio Virtual Cable)`) is active.
    pub virtual_mic_capture_name: Option<String>,
    pub virtual_mic_ready: bool,
    pub default_mic_is_virtual: bool,
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init_mta() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // S_OK (0) or S_FALSE (1) means we own a COM init reference; RPC_E_CHANGED_MODE does not.
        let should_uninit = hr.is_ok();
        Self { should_uninit }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

struct TaskMemGuard(*mut WAVEFORMATEX);

impl Drop for TaskMemGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CoTaskMemFree(Some(self.0 as *const _)) };
        }
    }
}

fn read_device_friendly_name(device: &IMMDevice) -> Option<String> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let prop = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let s = prop.to_string();
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }
}

fn is_third_party_remote_playback_hijack(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("todesk virtual audio")
        || lower.contains("sunlogin")
        || lower.contains("oray")
        || lower.contains("anydesk")
}

fn is_virtual_mic_render_sink(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.contains("cable input") && lower.contains("vb-audio"))
        || lower.contains("vb-audio virtual cable")
        || (lower.contains("virtual audio cable") && lower.contains("line"))
        || lower.contains("voicemeeter input")
}

fn is_virtual_mic_capture_source(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.contains("cable output") && lower.contains("vb-audio"))
        || (lower.contains("vb-audio") && lower.contains("cable"))
        || (lower.contains("virtual audio cable") && lower.contains("line"))
        || lower.contains("voicemeeter output")
}

fn create_enumerator() -> Result<IMMDeviceEnumerator, String> {
    unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(|e| format!("初始化 Windows 音频枚举器失败: {e}"))
    }
}

/// Inspect active Windows playback/capture audio endpoints to detect:
/// 1) Whether VB-CABLE (or compatible virtual loopback driver) is ready for real mic passthrough.
/// 2) Whether default playback is hijacked by a third-party remote virtual audio sink (e.g. ToDesk).
pub fn probe_audio_environment() -> AudioEnvironmentStatus {
    let _com = ComGuard::init_mta();
    let Ok(en) = create_enumerator() else {
        return AudioEnvironmentStatus {
            default_playback_name: None,
            playback_hijacked_by: None,
            default_capture_name: None,
            virtual_mic_render_name: None,
            virtual_mic_capture_name: None,
            virtual_mic_ready: false,
            default_mic_is_virtual: false,
        };
    };

    let default_playback_name = unsafe { en.GetDefaultAudioEndpoint(eRender, eConsole).ok() }
        .and_then(|d| read_device_friendly_name(&d));
    let playback_hijacked_by = default_playback_name
        .as_ref()
        .filter(|n| is_third_party_remote_playback_hijack(n))
        .cloned();

    let default_capture_name = unsafe { en.GetDefaultAudioEndpoint(eCapture, eConsole).ok() }
        .and_then(|d| read_device_friendly_name(&d));

    let mut virtual_mic_render_name = None;
    if let Ok(coll) = unsafe { en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) } {
        let count = unsafe { coll.GetCount().unwrap_or(0) };
        for i in 0..count {
            if let Ok(dev) = unsafe { coll.Item(i) } {
                if let Some(name) = read_device_friendly_name(&dev) {
                    if is_virtual_mic_render_sink(&name) {
                        virtual_mic_render_name = Some(name);
                        break;
                    }
                }
            }
        }
    }

    let mut virtual_mic_capture_name = None;
    if let Ok(coll) = unsafe { en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) } {
        let count = unsafe { coll.GetCount().unwrap_or(0) };
        for i in 0..count {
            if let Ok(dev) = unsafe { coll.Item(i) } {
                if let Some(name) = read_device_friendly_name(&dev) {
                    if is_virtual_mic_capture_source(&name) {
                        virtual_mic_capture_name = Some(name);
                        break;
                    }
                }
            }
        }
    }

    let default_mic_is_virtual = default_capture_name
        .as_deref()
        .is_some_and(is_virtual_mic_capture_source);
    let virtual_mic_ready = virtual_mic_render_name.is_some();

    AudioEnvironmentStatus {
        default_playback_name,
        playback_hijacked_by,
        default_capture_name,
        virtual_mic_render_name,
        virtual_mic_capture_name,
        virtual_mic_ready,
        default_mic_is_virtual,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SampleKind {
    Float32,
    Pcm16,
}

#[derive(Debug, Clone, Copy)]
struct ParsedWaveFormat {
    sample_rate: u32,
    channels: usize,
    sample_kind: SampleKind,
}

unsafe fn parse_wave_format(fmt_ptr: *const WAVEFORMATEX) -> Result<ParsedWaveFormat, String> {
    if fmt_ptr.is_null() {
        return Err("音频设备返回空格式指针".to_string());
    }
    let fmt = unsafe { std::ptr::read_unaligned(fmt_ptr) };
    let tag = fmt.wFormatTag;
    let channels = (fmt.nChannels as usize).max(1);
    let sample_rate = fmt.nSamplesPerSec.max(8000);
    let bits = fmt.wBitsPerSample;

    let sample_kind = if tag == WAVE_FORMAT_IEEE_FLOAT_TAG && bits == 32 {
        SampleKind::Float32
    } else if tag as u32 == WAVE_FORMAT_PCM && bits == 16 {
        SampleKind::Pcm16
    } else if tag as u32 == WAVE_FORMAT_EXTENSIBLE {
        let ext = unsafe { std::ptr::read_unaligned(fmt_ptr as *const WAVEFORMATEXTENSIBLE) };
        let sub = ext.SubFormat;
        if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT && bits == 32 {
            SampleKind::Float32
        } else if sub == KSDATAFORMAT_SUBTYPE_PCM && bits == 16 {
            SampleKind::Pcm16
        } else {
            return Err(format!(
                "暂不支持的音频混音子格式（{bits}-bit, {sample_rate}Hz）"
            ));
        }
    } else {
        return Err(format!(
            "暂不支持的音频格式（tag={tag}, {bits}-bit, {sample_rate}Hz）"
        ));
    };

    Ok(ParsedWaveFormat {
        sample_rate,
        channels,
        sample_kind,
    })
}

pub fn resample_mono_f32(input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if input.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return input.to_vec();
    }
    let out_len = ((input.len() as u64 * dst_rate as u64) / src_rate as u64).max(1) as usize;
    let ratio = src_rate as f64 / dst_rate as f64;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let s0 = input[idx.min(input.len() - 1)];
        let s1 = input[(idx + 1).min(input.len() - 1)];
        out.push(s0 + (s1 - s0) * frac);
    }
    out
}

pub fn f32_to_pcm16_le(samples: &[f32], out_bytes: &mut Vec<u8>) {
    out_bytes.reserve(samples.len() * 2);
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let q = (clamped * 32767.0).round() as i16;
        out_bytes.extend_from_slice(&q.to_le_bytes());
    }
}

pub fn pcm16_le_to_f32(bytes: &[u8]) -> Vec<f32> {
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let q = i16::from_le_bytes([chunk[0], chunk[1]]);
        out.push(q as f32 / 32768.0);
    }
    out
}

/// Capture live audio from the client PC's default microphone via Windows WASAPI shared mode,
/// convert to 48kHz mono 16-bit LE PCM 20ms frames (`1920 bytes`), and push each frame to `on_frame`.
/// Blocks until `stop_flag` becomes `true` or `on_frame` returns `Err`.
pub fn run_client_mic_capture<F>(
    stop_flag: Arc<AtomicBool>,
    mut on_frame: F,
) -> Result<(), String>
where
    F: FnMut(&[u8], u8) -> Result<(), String>,
{
    let _com = ComGuard::init_mta();
    let en = create_enumerator()?;
    let device = unsafe { en.GetDefaultAudioEndpoint(eCapture, eConsole) }
        .map_err(|_| "未检测到本机可用麦克风，请确认本机已接入麦克风并允许系统访问".to_string())?;

    let audio_client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|e| format!("激活本机麦克风音频接口失败: {e}"))?;

    let mix_ptr = unsafe { audio_client.GetMixFormat() }
        .map_err(|e| format!("读取麦克风音频格式失败: {e}"))?;
    let _fmt_guard = TaskMemGuard(mix_ptr);
    let parsed = unsafe { parse_wave_format(mix_ptr)? };

    // 100ms shared-mode capture buffer (100ns units)
    unsafe {
        audio_client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, mix_ptr, None)
            .map_err(|e| format!("初始化本机麦克风采集失败（可能未授予隐私权限）: {e}"))?;
    }
    let capture_client: IAudioCaptureClient = unsafe { audio_client.GetService() }
        .map_err(|e| format!("获取麦克风采集句柄失败: {e}"))?;

    unsafe {
        audio_client
            .Start()
            .map_err(|e| format!("启动本机麦克风采集失败: {e}"))?;
    }

    let mut pending_48k: Vec<f32> = Vec::with_capacity(MIC_FRAME_SAMPLES * 2);
    let mut wire_buf: Vec<u8> = Vec::with_capacity(MIC_FRAME_BYTES);
    let mut run_res = Ok(());

    while !stop_flag.load(Ordering::Relaxed) {
        let packet_frames = unsafe { capture_client.GetNextPacketSize().unwrap_or(0) };
        if packet_frames == 0 {
            std::thread::sleep(Duration::from_millis(8));
            continue;
        }

        let mut data_ptr = std::ptr::null_mut();
        let mut frames_read = 0u32;
        let mut flags = 0u32;
        let got = unsafe {
            capture_client.GetBuffer(&mut data_ptr, &mut frames_read, &mut flags, None, None)
        };
        if got.is_err() {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }

        let n_frames = frames_read as usize;
        let mut mono_src = Vec::with_capacity(n_frames);
        let is_silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data_ptr.is_null();

        if is_silent {
            mono_src.resize(n_frames, 0.0f32);
        } else {
            let ch = parsed.channels;
            match parsed.sample_kind {
                SampleKind::Float32 => {
                    let slice = unsafe {
                        std::slice::from_raw_parts(data_ptr as *const f32, n_frames * ch)
                    };
                    for frame in slice.chunks_exact(ch) {
                        let sum: f32 = frame.iter().copied().sum();
                        mono_src.push(sum / ch as f32);
                    }
                }
                SampleKind::Pcm16 => {
                    let slice = unsafe {
                        std::slice::from_raw_parts(data_ptr as *const i16, n_frames * ch)
                    };
                    for frame in slice.chunks_exact(ch) {
                        let sum: f32 = frame.iter().map(|&v| v as f32 / 32768.0).sum();
                        mono_src.push(sum / ch as f32);
                    }
                }
            }
        }

        let _ = unsafe { capture_client.ReleaseBuffer(frames_read) };

        let resampled = resample_mono_f32(&mono_src, parsed.sample_rate, MIC_WIRE_SAMPLE_RATE);
        pending_48k.extend_from_slice(&resampled);

        while pending_48k.len() >= MIC_FRAME_SAMPLES {
            let frame_slice = &pending_48k[..MIC_FRAME_SAMPLES];
            let rms = (frame_slice.iter().map(|s| s * s).sum::<f32>()
                / MIC_FRAME_SAMPLES as f32)
                .sqrt();
            let level_pct = ((rms * 280.0).min(100.0)) as u8;

            wire_buf.clear();
            f32_to_pcm16_le(frame_slice, &mut wire_buf);
            pending_48k.drain(..MIC_FRAME_SAMPLES);

            if let Err(err) = on_frame(&wire_buf, level_pct) {
                run_res = Err(err);
                break;
            }
        }
        if run_res.is_err() {
            break;
        }
    }

    let _ = unsafe { audio_client.Stop() };
    run_res
}

fn find_virtual_mic_render_device(en: &IMMDeviceEnumerator) -> Result<(IMMDevice, String), String> {
    let coll = unsafe { en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }
        .map_err(|e| format!("枚举被控机播放设备失败: {e}"))?;
    let count = unsafe { coll.GetCount().unwrap_or(0) };
    for i in 0..count {
        if let Ok(dev) = unsafe { coll.Item(i) } {
            if let Some(name) = read_device_friendly_name(&dev) {
                if is_virtual_mic_render_sink(&name) {
                    return Ok((dev, name));
                }
            }
        }
    }
    Err("VIRTUAL_MIC_MISSING: 被控机尚未安装免费虚拟麦克风驱动（VB-CABLE），请在被控机 FineDesk 高级诊断或音频设置中点击一键安装。".to_string())
}

/// Play incoming 48kHz mono 16-bit LE PCM chunks from the remote client directly into the host's
/// virtual loopback render endpoint (`CABLE Input (VB-Audio Virtual Cable)`), which the kernel
/// driver exposes in real time as the host's microphone (`CABLE Output`) to WeChat, meetings, etc.
pub fn run_host_virtual_mic_playback(
    rx: Receiver<Vec<u8>>,
    stop_flag: Arc<AtomicBool>,
) -> Result<String, String> {
    let _com = ComGuard::init_mta();
    let en = create_enumerator()?;
    let (device, dev_name) = find_virtual_mic_render_device(&en)?;

    let audio_client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|e| format!("激活虚拟麦克风注入端（{dev_name}）失败: {e}"))?;
    let mix_ptr = unsafe { audio_client.GetMixFormat() }
        .map_err(|e| format!("读取虚拟麦克风格式失败: {e}"))?;
    let _fmt_guard = TaskMemGuard(mix_ptr);
    let parsed = unsafe { parse_wave_format(mix_ptr)? };

    // 100ms shared-mode buffer keeps latency low while absorbing WAN micro-jitter
    unsafe {
        audio_client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, mix_ptr, None)
            .map_err(|e| format!("初始化虚拟麦克风回放失败: {e}"))?;
    }
    let buffer_frames = unsafe { audio_client.GetBufferSize() }
        .map_err(|e| format!("读取音频缓冲区大小失败: {e}"))? as usize;
    let render_client: IAudioRenderClient = unsafe { audio_client.GetService() }
        .map_err(|e| format!("获取虚拟麦克风写入句柄失败: {e}"))?;

    unsafe {
        audio_client
            .Start()
            .map_err(|e| format!("启动虚拟麦克风播放失败: {e}"))?;
    }

    let mut queue: Vec<f32> = Vec::with_capacity(parsed.sample_rate as usize / 4);
    let max_queue_samples = (parsed.sample_rate as usize * 90) / 1000; // cap latency <= 90ms
    let mut last_rx = Instant::now();

    while !stop_flag.load(Ordering::Relaxed) {
        // Drain all available network packets quickly
        loop {
            match rx.try_recv() {
                Ok(chunk) => {
                    last_rx = Instant::now();
                    let mono_48k = pcm16_le_to_f32(&chunk);
                    let dst_mono =
                        resample_mono_f32(&mono_48k, MIC_WIRE_SAMPLE_RATE, parsed.sample_rate);
                    queue.extend_from_slice(&dst_mono);
                    if queue.len() > max_queue_samples {
                        let excess = queue.len() - max_queue_samples;
                        queue.drain(..excess);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    stop_flag.store(true, Ordering::Relaxed);
                    break;
                }
            }
        }
        if stop_flag.load(Ordering::Relaxed) {
            break;
        }

        let padding = unsafe { audio_client.GetCurrentPadding().unwrap_or(0) } as usize;
        let avail = buffer_frames.saturating_sub(padding);
        if avail == 0 {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }

        let frames_to_write = if !queue.is_empty() {
            queue.len().min(avail)
        } else if last_rx.elapsed() >= Duration::from_millis(100) {
            // Feed silence so the virtual driver never repeats stale tail samples
            avail.min((parsed.sample_rate as usize) / 50)
        } else {
            0
        };

        if frames_to_write == 0 {
            std::thread::sleep(Duration::from_millis(6));
            continue;
        }

        if let Ok(dst_ptr) = unsafe { render_client.GetBuffer(frames_to_write as u32) } {
            let is_silence = queue.is_empty();
            let ch = parsed.channels;
            if is_silence {
                let bytes_per_sample = match parsed.sample_kind {
                    SampleKind::Float32 => 4,
                    SampleKind::Pcm16 => 2,
                };
                unsafe {
                    std::ptr::write_bytes(dst_ptr, 0, frames_to_write * ch * bytes_per_sample);
                }
            } else {
                match parsed.sample_kind {
                    SampleKind::Float32 => {
                        let out = unsafe {
                            std::slice::from_raw_parts_mut(
                                dst_ptr as *mut f32,
                                frames_to_write * ch,
                            )
                        };
                        for (i, &s) in queue[..frames_to_write].iter().enumerate() {
                            for c in 0..ch {
                                out[i * ch + c] = s;
                            }
                        }
                    }
                    SampleKind::Pcm16 => {
                        let out = unsafe {
                            std::slice::from_raw_parts_mut(
                                dst_ptr as *mut i16,
                                frames_to_write * ch,
                            )
                        };
                        for (i, &s) in queue[..frames_to_write].iter().enumerate() {
                            let q = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
                            for c in 0..ch {
                                out[i * ch + c] = q;
                            }
                        }
                    }
                }
                queue.drain(..frames_to_write);
            }
            let _ = unsafe { render_client.ReleaseBuffer(frames_to_write as u32, 0) };
        }
    }

    let _ = unsafe { audio_client.Stop() };
    Ok(dev_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_and_roundtrips_pcm16_cleanly() {
        let src: Vec<f32> = (0..441).map(|i| (i as f32 / 441.0 * 2.0 - 1.0) * 0.5).collect();
        let dst = resample_mono_f32(&src, 44_100, 48_000);
        assert_eq!(dst.len(), 480);
        assert!(dst.iter().all(|s| s.abs() <= 0.51));

        let mut bytes = Vec::new();
        f32_to_pcm16_le(&dst, &mut bytes);
        assert_eq!(bytes.len(), 960);
        let back = pcm16_le_to_f32(&bytes);
        assert_eq!(back.len(), 480);
        assert!((back[100] - dst[100]).abs() < 0.001);
    }

    #[test]
    fn detects_vbcable_and_hijack_device_names() {
        assert!(is_virtual_mic_render_sink("CABLE Input (VB-Audio Virtual Cable)"));
        assert!(is_virtual_mic_capture_source("CABLE Output (VB-Audio Virtual Cable)"));
        assert!(is_third_party_remote_playback_hijack("扬声器 (ToDesk Virtual Audio)"));
        assert!(!is_third_party_remote_playback_hijack("扬声器 (UGREEN CM564 USB Audio )"));
    }

    #[test]
    fn probe_audio_environment_runs_safely_on_windows() {
        let st = probe_audio_environment();
        // Should return cleanly without panicking even if no virtual driver is installed yet
        assert_eq!(st.virtual_mic_ready, st.virtual_mic_render_name.is_some());
    }
}
