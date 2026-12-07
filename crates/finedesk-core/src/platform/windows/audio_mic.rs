use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, DEVICE_STATE_ACTIVE, ERole,
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture,
    eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::Media::KernelStreaming::{
    KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE,
};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::core::{GUID, HRESULT, PCWSTR};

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

fn is_playback_hijack_or_virtual_loopback(name: &str) -> bool {
    is_third_party_remote_playback_hijack(name) || is_virtual_mic_render_sink(name)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackSinkCandidate {
    pub device_id: String,
    pub friendly_name: String,
    pub is_default: bool,
    /// `"recommended_virtual"` | `"recommended_digital"` | `"candidate_monitor"` |
    /// `"other_playback"` | `"blocked_loopback"` | `"blocked_hijack"`
    pub category: String,
    pub safe_for_mute_sink: bool,
    pub recommended: bool,
    pub reason: String,
}

fn is_virtual_mic_render_sink(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.contains("cable input") && lower.contains("vb-audio"))
        || (lower.contains("cable in ") && lower.contains("vb-audio"))
        || lower.contains("vb-audio virtual cable")
        || (lower.contains("virtual audio cable") && lower.contains("line"))
        || lower.contains("voicemeeter")
}

fn is_dedicated_silent_virtual_speaker(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("steam streaming speakers")
        || lower.contains("virtual speaker")
        || lower.contains("vb-audio hi-fi")
        || lower.contains("headless audio")
}

fn is_digital_spdif_output(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("digital output")
        || lower.contains("spdif")
        || lower.contains("s/pdif")
        || lower.contains("optical")
        || name.contains("数字输出")
        || name.contains("光纤")
}

fn is_monitor_display_audio(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("nvidia high definition audio")
        || lower.contains("amd high definition audio")
        || lower.contains("intel(r) display audio")
        || lower.contains("display audio")
        || lower.contains("hdmi")
        || lower.contains("displayport")
}

pub fn classify_playback_sink(friendly_name: &str, is_default: bool) -> (String, bool, bool, String, u8) {
    if is_virtual_mic_render_sink(friendly_name) {
        return (
            "blocked_loopback".into(),
            false,
            false,
            "禁止 · 虚拟麦克风通道（选用会把系统声音灌回麦克风导致回声）".into(),
            90,
        );
    }
    if is_third_party_remote_playback_hijack(friendly_name) {
        return (
            "blocked_hijack".into(),
            false,
            false,
            "禁止 · 第三方远控虚拟声卡（稳定性不可控）".into(),
            85,
        );
    }
    if is_dedicated_silent_virtual_speaker(friendly_name) {
        let ok = !is_default;
        return (
            "recommended_virtual".into(),
            ok,
            ok,
            if is_default {
                "当前默认播放设备".into()
            } else {
                "推荐 · 专用静音虚拟扬声器（远控时自动切入、断开自动恢复）".into()
            },
            if is_default { 70 } else { 10 },
        );
    }
    if is_digital_spdif_output(friendly_name) {
        let ok = !is_default;
        return (
            "recommended_digital".into(),
            ok,
            ok,
            if is_default {
                "当前默认播放设备".into()
            } else {
                "推荐 · 主板光纤/数字音频口（未接光纤音箱时完全静音，免装驱动）".into()
            },
            if is_default { 72 } else { 20 },
        );
    }
    if is_monitor_display_audio(friendly_name) {
        let ok = !is_default;
        return (
            "candidate_monitor".into(),
            ok,
            false,
            if is_default {
                "当前默认播放设备".into()
            } else {
                "可选 · 显示器音频口（无内置音箱或已调至静音时可用）".into()
            },
            if is_default { 74 } else { 30 },
        );
    }
    let ok = !is_default;
    (
        "other_playback".into(),
        ok,
        false,
        if is_default {
            "当前默认物理扬声器（远控时正是要将其静音）".into()
        } else {
            "备用播放设备（请确认未连接外放音箱后再手动选用）".into()
        },
        if is_default { 76 } else { 50 },
    )
}

pub fn finalize_sink_candidates(mut items: Vec<(u8, PlaybackSinkCandidate)>) -> Vec<PlaybackSinkCandidate> {
    items.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.friendly_name.cmp(&b.1.friendly_name)));
    let mut list: Vec<PlaybackSinkCandidate> = items.into_iter().map(|(_, c)| c).collect();

    // If no virtual or digital S/PDIF sink exists, promote the first safe monitor display audio sink
    let has_top_rec = list.iter().any(|c| c.safe_for_mute_sink && c.recommended);
    if !has_top_rec {
        if let Some(mon) = list
            .iter_mut()
            .find(|c| c.safe_for_mute_sink && c.category == "candidate_monitor")
        {
            mon.recommended = true;
        }
    }
    list
}

/// Enumerate all active Windows playback endpoints with safety classification for Sunshine `virtual_sink`.
pub fn list_playback_sink_candidates() -> Vec<PlaybackSinkCandidate> {
    let _com = ComGuard::init_mta();
    let Ok(en) = create_enumerator() else {
        return Vec::new();
    };
    let default_id = unsafe { en.GetDefaultAudioEndpoint(eRender, eConsole).ok() }
        .and_then(|d| read_device_id(&d));

    let mut ranked: Vec<(u8, PlaybackSinkCandidate)> = Vec::new();
    if let Ok(coll) = unsafe { en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) } {
        let count = unsafe { coll.GetCount().unwrap_or(0) };
        for i in 0..count {
            if let Ok(dev) = unsafe { coll.Item(i) } {
                if let (Some(id), Some(name)) =
                    (read_device_id(&dev), read_device_friendly_name(&dev))
                {
                    let is_default = default_id
                        .as_deref()
                        .is_some_and(|def| def.eq_ignore_ascii_case(&id));
                    let (category, safe_for_mute_sink, recommended, reason, rank) =
                        classify_playback_sink(&name, is_default);
                    ranked.push((
                        rank,
                        PlaybackSinkCandidate {
                            device_id: id,
                            friendly_name: name,
                            is_default,
                            category,
                            safe_for_mute_sink,
                            recommended,
                            reason,
                        },
                    ));
                }
            }
        }
    }
    finalize_sink_candidates(ranked)
}

/// Pick the safest automatic silent virtual sink (never auto-picks physical Bluetooth/USB speakers,
/// VB-CABLE loopback, or third-party hijackers).
pub fn pick_best_silent_virtual_sink(
    candidates: &[PlaybackSinkCandidate],
) -> Option<PlaybackSinkCandidate> {
    candidates
        .iter()
        .find(|c| c.safe_for_mute_sink && c.recommended)
        .cloned()
}

pub fn match_configured_sink<'a>(
    configured: &str,
    candidates: &'a [PlaybackSinkCandidate],
) -> Option<&'a PlaybackSinkCandidate> {
    let clean = configured.trim();
    if clean.is_empty() {
        return None;
    }
    candidates.iter().find(|c| {
        c.device_id.eq_ignore_ascii_case(clean)
            || c.friendly_name.eq_ignore_ascii_case(clean)
            || c.friendly_name
                .to_ascii_lowercase()
                .contains(&clean.to_ascii_lowercase())
    })
}

fn is_virtual_mic_capture_source(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.contains("cable output") && lower.contains("vb-audio"))
        || (lower.contains("vb-audio") && lower.contains("cable"))
        || (lower.contains("virtual audio cable") && lower.contains("line"))
        || lower.contains("voicemeeter output")
}

fn is_capture_hijack_or_virtual(name: &str) -> bool {
    is_virtual_mic_capture_source(name) || is_third_party_remote_playback_hijack(name)
}

fn read_device_id(device: &IMMDevice) -> Option<String> {
    unsafe {
        let pwstr = device.GetId().ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const _));
        s.filter(|id| !id.trim().is_empty())
    }
}

// Undocumented-but-universal Windows Vista/7/8/10/11 COM interface for setting default audio endpoints
// (`CPolicyConfigClient` / `IPolicyConfig`), used cleanly with strict null/HRESULT checks.
const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

#[repr(C)]
struct IPolicyConfigVtbl {
    query_interface: unsafe extern "system" fn(*mut std::ffi::c_void, *const GUID, *mut *mut std::ffi::c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32,
    _get_mix_format: *const std::ffi::c_void,
    _get_device_format: *const std::ffi::c_void,
    _reset_device_format: *const std::ffi::c_void,
    _set_device_format: *const std::ffi::c_void,
    _get_processing_period: *const std::ffi::c_void,
    _set_processing_period: *const std::ffi::c_void,
    _get_share_mode: *const std::ffi::c_void,
    _set_share_mode: *const std::ffi::c_void,
    _get_property_value: *const std::ffi::c_void,
    _set_property_value: *const std::ffi::c_void,
    set_default_endpoint: unsafe extern "system" fn(*mut std::ffi::c_void, PCWSTR, ERole) -> HRESULT,
}

#[repr(C)]
struct IPolicyConfigRaw {
    vtbl: *const IPolicyConfigVtbl,
}

pub fn set_windows_default_audio_endpoint(device_id: &str) -> Result<(), String> {
    if device_id.trim().is_empty() {
        return Err("音频设备 ID 为空".to_string());
    }
    let _com = ComGuard::init_mta();
    let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut raw_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let hr = windows::Win32::System::Com::CoCreateInstance(
            &CLSID_POLICY_CONFIG_CLIENT,
            None,
            CLSCTX_ALL,
        )
        .and_then(|unk: windows::core::IUnknown| {
            let vtbl_qi = windows::core::Interface::as_raw(&unk);
            let unk_vtbl = *(vtbl_qi as *const *const IPolicyConfigVtbl);
            let qi_hr = ((*unk_vtbl).query_interface)(vtbl_qi, &IID_POLICY_CONFIG, &mut raw_ptr);
            qi_hr.ok()
        });
        if let Err(e) = hr {
            return Err(format!("初始化系统音频策略接口失败: {e}"));
        }
        if raw_ptr.is_null() {
            return Err("系统音频策略接口返回空指针".to_string());
        }
        let cfg = raw_ptr as *mut IPolicyConfigRaw;
        let vtbl = (*cfg).vtbl;
        let hr_console = ((*vtbl).set_default_endpoint)(raw_ptr, PCWSTR(wide.as_ptr()), eConsole);
        let hr_multi =
            ((*vtbl).set_default_endpoint)(raw_ptr, PCWSTR(wide.as_ptr()), eMultimedia);
        let hr_comm =
            ((*vtbl).set_default_endpoint)(raw_ptr, PCWSTR(wide.as_ptr()), eCommunications);
        ((*vtbl).release)(raw_ptr);
        if hr_console.is_err() {
            return Err(format!("切换系统默认音频设备失败: {hr_console:?}"));
        }
        if hr_multi.is_err() {
            return Err(format!("切换系统默认多媒体音频设备失败: {hr_multi:?}"));
        }
        if hr_comm.is_err() {
            return Err(format!("切换系统默认通信音频设备失败: {hr_comm:?}"));
        }
    }
    Ok(())
}

/// Captures the host's previous default recording device, switches to `CABLE Output` while
/// remote mic passthrough is live, and restores the physical mic cleanly when dropped.
pub struct HostVirtualMicSwitchState {
    pub prev_console_id: Option<String>,
    pub prev_comm_id: Option<String>,
    pub switched_to_virtual: bool,
}

pub fn activate_host_virtual_mic_default() -> HostVirtualMicSwitchState {
    let _com = ComGuard::init_mta();
    let Ok(en) = create_enumerator() else {
        return HostVirtualMicSwitchState {
            prev_console_id: None,
            prev_comm_id: None,
            switched_to_virtual: false,
        };
    };

    let prev_console_dev = unsafe { en.GetDefaultAudioEndpoint(eCapture, eConsole).ok() };
    let prev_console_id = prev_console_dev.as_ref().and_then(read_device_id);
    let prev_console_name = prev_console_dev
        .as_ref()
        .and_then(read_device_friendly_name);
    let prev_comm_id = unsafe { en.GetDefaultAudioEndpoint(eCapture, eCommunications).ok() }
        .and_then(|d| read_device_id(&d));

    // If default mic is already CABLE Output, leave user's explicit choice untouched on start & exit
    if prev_console_name
        .as_deref()
        .is_some_and(is_virtual_mic_capture_source)
    {
        return HostVirtualMicSwitchState {
            prev_console_id: None,
            prev_comm_id: None,
            switched_to_virtual: false,
        };
    }

    let mut cable_capture_id: Option<String> = None;
    if let Ok(coll) = unsafe { en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) } {
        let count = unsafe { coll.GetCount().unwrap_or(0) };
        for i in 0..count {
            if let Ok(dev) = unsafe { coll.Item(i) } {
                if let Some(name) = read_device_friendly_name(&dev) {
                    if is_virtual_mic_capture_source(&name) {
                        cable_capture_id = read_device_id(&dev);
                        break;
                    }
                }
            }
        }
    }

    if let Some(ref target_id) = cable_capture_id {
        if set_windows_default_audio_endpoint(target_id).is_ok() {
            return HostVirtualMicSwitchState {
                prev_console_id,
                prev_comm_id,
                switched_to_virtual: true,
            };
        }
    }

    HostVirtualMicSwitchState {
        prev_console_id: None,
        prev_comm_id: None,
        switched_to_virtual: false,
    }
}

pub fn restore_host_previous_mic_default(state: &HostVirtualMicSwitchState) {
    if !state.switched_to_virtual {
        return;
    }
    if let Some(ref id) = state.prev_console_id {
        let _ = set_windows_default_audio_endpoint(id);
    } else if let Some(ref id) = state.prev_comm_id {
        let _ = set_windows_default_audio_endpoint(id);
    }
}

/// One-click audio routing healer (idle / post-VB-CABLE install):
/// 1) If default playback is hijacked by `CABLE Input` / `ToDesk Virtual Audio`, switches back to the first physical speaker.
/// 2) If default capture (mic) is stuck on `CABLE Output` / third-party virtual mic, switches back to the first physical mic
///    so local apps (WeChat, voice input, meetings) work natively while idle; FineDesk will auto-switch to `CABLE Output`
///    only while a remote mic session is active and restore the physical mic immediately upon disconnect.
pub fn auto_fix_audio_routing_for_remote() -> Result<String, String> {
    let _com = ComGuard::init_mta();
    let en = create_enumerator()?;
    let mut actions: Vec<String> = Vec::new();

    // 1. Heal playback if hijacked by virtual loopback / third-party remote audio driver
    let cur_playback_name = unsafe { en.GetDefaultAudioEndpoint(eRender, eConsole).ok() }
        .and_then(|d| read_device_friendly_name(&d));
    if cur_playback_name
        .as_deref()
        .is_some_and(is_playback_hijack_or_virtual_loopback)
    {
        let mut best_speaker: Option<(String, String)> = None;
        if let Ok(coll) = unsafe { en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) } {
            let count = unsafe { coll.GetCount().unwrap_or(0) };
            for i in 0..count {
                if let Ok(dev) = unsafe { coll.Item(i) } {
                    if let (Some(name), Some(id)) =
                        (read_device_friendly_name(&dev), read_device_id(&dev))
                    {
                        if !is_playback_hijack_or_virtual_loopback(&name) {
                            best_speaker = Some((id, name));
                            break;
                        }
                    }
                }
            }
        }
        if let Some((id, name)) = best_speaker {
            set_windows_default_audio_endpoint(&id)?;
            actions.push(format!("已将默认播放设备切回物理扬声器「{name}」"));
        } else {
            return Err("未找到可用的物理扬声器，请点击「打开系统声音设置」手动选择播放设备。".into());
        }
    }

    // 2. Heal capture (mic) if hijacked by CABLE Output / virtual mic when idle
    let cur_capture_name = unsafe { en.GetDefaultAudioEndpoint(eCapture, eConsole).ok() }
        .and_then(|d| read_device_friendly_name(&d));
    if cur_capture_name
        .as_deref()
        .is_some_and(is_capture_hijack_or_virtual)
    {
        let mut best_mic: Option<(String, String)> = None;
        if let Ok(coll) = unsafe { en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) } {
            let count = unsafe { coll.GetCount().unwrap_or(0) };
            for i in 0..count {
                if let Ok(dev) = unsafe { coll.Item(i) } {
                    if let (Some(name), Some(id)) =
                        (read_device_friendly_name(&dev), read_device_id(&dev))
                    {
                        if !is_capture_hijack_or_virtual(&name) {
                            best_mic = Some((id, name));
                            break;
                        }
                    }
                }
            }
        }
        if let Some((id, name)) = best_mic {
            set_windows_default_audio_endpoint(&id)?;
            actions.push(format!("已将默认麦克风切回物理麦「{name}」"));
        }
    }

    if actions.is_empty() {
        Ok("当前默认扬声器与物理麦克风均正常，无需修改（远控开麦时会自动临时切至虚拟麦，断开自动恢复）。".to_string())
    } else {
        Ok(actions.join("；"))
    }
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
        .filter(|n| is_playback_hijack_or_virtual_loopback(n))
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

/// Decode an arbitrarily chunked TCP byte stream of 16-bit LE PCM samples without ever losing
/// alignment when a TCP segment boundary splits a 2-byte sample in half.
pub fn decode_pcm16_stream_chunk(chunk: &[u8], carry: &mut Option<u8>) -> Vec<f32> {
    if chunk.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity((chunk.len() + 1) / 2);
    let mut slice = chunk;
    if let Some(prev) = carry.take() {
        let q = i16::from_le_bytes([prev, slice[0]]);
        out.push(q as f32 / 32768.0);
        slice = &slice[1..];
    }
    for pair in slice.chunks_exact(2) {
        let q = i16::from_le_bytes([pair[0], pair[1]]);
        out.push(q as f32 / 32768.0);
    }
    if slice.len() % 2 == 1 {
        *carry = Some(slice[slice.len() - 1]);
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
    let mut pcm_carry: Option<u8> = None;

    while !stop_flag.load(Ordering::Relaxed) {
        // Drain all available network packets quickly
        loop {
            match rx.try_recv() {
                Ok(chunk) => {
                    last_rx = Instant::now();
                    let mono_48k = decode_pcm16_stream_chunk(&chunk, &mut pcm_carry);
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
        assert!(is_playback_hijack_or_virtual_loopback("CABLE Input (VB-Audio Virtual Cable)"));
        assert!(is_playback_hijack_or_virtual_loopback("扬声器 (ToDesk Virtual Audio)"));
        assert!(!is_playback_hijack_or_virtual_loopback("扬声器 (UGREEN CM564 USB Audio )"));
        assert!(is_capture_hijack_or_virtual("CABLE Output (VB-Audio Virtual Cable)"));
        assert!(is_capture_hijack_or_virtual("麦克风 (ToDesk Virtual Audio)"));
        assert!(!is_capture_hijack_or_virtual("麦克风 (UGREEN CM564 USB Audio )"));
    }

    #[test]
    fn decodes_pcm16_stream_cleanly_across_odd_tcp_splits() {
        let src: Vec<f32> = vec![0.0, 0.25, -0.5, 0.75, -0.125, 0.5];
        let mut raw = Vec::new();
        f32_to_pcm16_le(&src, &mut raw);
        assert_eq!(raw.len(), 12);

        // Split at odd byte boundaries: [0..3], [3..4], [4..9], [9..12]
        let mut carry = None;
        let mut decoded = Vec::new();
        decoded.extend(decode_pcm16_stream_chunk(&raw[0..3], &mut carry));
        assert!(carry.is_some());
        decoded.extend(decode_pcm16_stream_chunk(&raw[3..4], &mut carry));
        assert!(carry.is_none());
        decoded.extend(decode_pcm16_stream_chunk(&raw[4..9], &mut carry));
        assert!(carry.is_some());
        decoded.extend(decode_pcm16_stream_chunk(&raw[9..12], &mut carry));
        assert!(carry.is_none());

        assert_eq!(decoded.len(), src.len());
        for (a, b) in decoded.iter().zip(src.iter()) {
            assert!((a - b).abs() < 0.001, "expected {b}, got {a}");
        }
    }

    #[test]
    fn probe_audio_environment_runs_safely_on_windows() {
        let st = probe_audio_environment();
        // Should return cleanly without panicking even if no virtual driver is installed yet
        assert_eq!(st.virtual_mic_ready, st.virtual_mic_render_name.is_some());
    }

    #[test]
    #[ignore = "Real Windows hardware test: requires VB-CABLE installed on test host"]
    fn live_hardware_audio_loopback_and_policy_switch() {
        let before = probe_audio_environment();
        println!("BEFORE audio env: {before:?}");
        assert!(
            before.virtual_mic_ready,
            "VB-CABLE must be installed to run live hardware loopback test"
        );

        // 1. Verify IPolicyConfig switching to another mic and auto-switching back to CABLE Output
        let _com = ComGuard::init_mta();
        let en = create_enumerator().unwrap();
        let original_cap_id = unsafe { en.GetDefaultAudioEndpoint(eCapture, eConsole).ok() }
            .and_then(|d| read_device_id(&d));
        let mut alt_mic: Option<(String, String)> = None;
        if let Ok(coll) = unsafe { en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) } {
            let count = unsafe { coll.GetCount().unwrap_or(0) };
            for i in 0..count {
                if let Ok(dev) = unsafe { coll.Item(i) } {
                    if let (Some(name), Some(id)) =
                        (read_device_friendly_name(&dev), read_device_id(&dev))
                    {
                        if !is_virtual_mic_capture_source(&name) {
                            alt_mic = Some((id, name));
                            break;
                        }
                    }
                }
            }
        }
        if let Some((alt_id, alt_name)) = alt_mic {
            set_windows_default_audio_endpoint(&alt_id).expect("switch default mic to physical");
            let mid = probe_audio_environment();
            println!("SWITCHED to physical: {:?}", mid.default_capture_name);
            assert_eq!(mid.default_capture_name.as_deref(), Some(alt_name.as_str()));

            let sw = activate_host_virtual_mic_default();
            assert!(sw.switched_to_virtual, "expected auto-switch to CABLE Output");
            let during = probe_audio_environment();
            println!("AUTO-SWITCHED to virtual: {:?}", during.default_capture_name);
            assert!(during.default_mic_is_virtual);

            restore_host_previous_mic_default(&sw);
            let restored = probe_audio_environment();
            println!("RESTORED to physical: {:?}", restored.default_capture_name);
            assert_eq!(restored.default_capture_name.as_deref(), Some(alt_name.as_str()));

            // Put back exact original user device
            if let Some(ref orig_id) = original_cap_id {
                set_windows_default_audio_endpoint(orig_id).expect("restore original user mic");
            }
        }

        // Ensure default capture is CABLE Output during loopback measurement
        let loop_guard = activate_host_virtual_mic_default();

        // 2. Verify real WASAPI render -> CABLE Input -> kernel loopback -> CABLE Output -> WASAPI capture
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(64);
        let stop_play = Arc::new(AtomicBool::new(false));
        let sp_clone = stop_play.clone();
        let play_handle =
            std::thread::spawn(move || run_host_virtual_mic_playback(rx, sp_clone));

        let stop_cap = Arc::new(AtomicBool::new(false));
        let sc_clone = stop_cap.clone();
        let max_level = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let ml_clone = max_level.clone();
        let frames_seen = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let fs_clone = frames_seen.clone();

        let cap_handle = std::thread::spawn(move || {
            run_client_mic_capture(sc_clone, |_frame, level| {
                fs_clone.fetch_add(1, Ordering::Relaxed);
                ml_clone.fetch_max(level, Ordering::Relaxed);
                Ok(())
            })
        });

        // Stream 600ms of 440Hz sine tone with intentional odd-byte TCP chunking (959 + 961 bytes)
        let mut phase = 0.0f32;
        let phase_step = 2.0 * std::f32::consts::PI * 440.0 / 48_000.0;
        for _ in 0..30 {
            let mut samples = Vec::with_capacity(MIC_FRAME_SAMPLES);
            for _ in 0..MIC_FRAME_SAMPLES {
                samples.push((phase).sin() * 0.45);
                phase += phase_step;
            }
            let mut raw = Vec::with_capacity(MIC_FRAME_BYTES);
            f32_to_pcm16_le(&samples, &mut raw);
            let _ = tx.send(raw[..959].to_vec());
            let _ = tx.send(raw[959..].to_vec());
            std::thread::sleep(Duration::from_millis(20));
        }

        std::thread::sleep(Duration::from_millis(120));
        stop_play.store(true, Ordering::SeqCst);
        stop_cap.store(true, Ordering::SeqCst);
        drop(tx);

        let play_res = play_handle.join().expect("play thread joined");
        let cap_res = cap_handle.join().expect("cap thread joined");
        restore_host_previous_mic_default(&loop_guard);

        let peak = max_level.load(Ordering::Relaxed);
        let frames = frames_seen.load(Ordering::Relaxed);
        println!("LIVE LOOPBACK RESULT: play={play_res:?}, cap={cap_res:?}, frames={frames}, peak_level={peak}");
        assert!(play_res.is_ok(), "virtual mic playback failed: {play_res:?}");
        assert!(cap_res.is_ok(), "mic capture failed: {cap_res:?}");
        assert!(frames >= 10, "expected >= 10 captured 20ms frames, got {frames}");
        assert!(
            peak >= 15,
            "expected live 440Hz audio peak >= 15 on CABLE Output, got {peak}"
        );
    }

    #[test]
    fn classifies_host_mute_sink_candidates_safely() {
        let raw = vec![
            ("id-ugreen", "扬声器 (UGREEN CM564 USB Audio )", true),
            ("id-todesk", "扬声器 (ToDesk Virtual Audio)", false),
            ("id-cable", "CABLE Input (VB-Audio Virtual Cable)", false),
            ("id-cable16", "CABLE In 16ch (VB-Audio Virtual Cable)", false),
            ("id-bt", "扬声器 (HK Onyx Studio 6 Stereo)", false),
            ("id-dell", "DELL U2724D (NVIDIA High Definition Audio)", false),
            ("id-spdif", "Realtek Digital Output (Realtek High Definition Audio)", false),
        ];
        let ranked: Vec<_> = raw
            .into_iter()
            .map(|(id, name, is_def)| {
                let (cat, safe, rec, reason, rank) = classify_playback_sink(name, is_def);
                (
                    rank,
                    PlaybackSinkCandidate {
                        device_id: id.into(),
                        friendly_name: name.into(),
                        is_default: is_def,
                        category: cat,
                        safe_for_mute_sink: safe,
                        recommended: rec,
                        reason,
                    },
                )
            })
            .collect();
        let list = finalize_sink_candidates(ranked);

        // Best auto-selected sink on an Office PC without Steam MUST be Realtek Digital Output
        let best = pick_best_silent_virtual_sink(&list).expect("should pick S/PDIF");
        assert_eq!(best.device_id, "id-spdif");
        assert_eq!(best.category, "recommended_digital");

        // VB-CABLE & ToDesk & current default UGREEN must all be unsafe
        for blocked_id in ["id-cable", "id-cable16", "id-todesk", "id-ugreen"] {
            let item = list.iter().find(|c| c.device_id == blocked_id).unwrap();
            assert!(!item.safe_for_mute_sink, "{blocked_id} must be blocked");
        }
        // Bluetooth speaker must NOT be auto-recommended
        let bt = list.iter().find(|c| c.device_id == "id-bt").unwrap();
        assert!(!bt.recommended);
    }

    #[test]
    fn live_windows_playback_sink_candidates_filter_unsafe_loopback_cleanly() {
        let list = list_playback_sink_candidates();
        if std::env::var_os("CI").is_none() {
            assert!(
                !list.is_empty(),
                "Windows host should enumerate at least one playback device"
            );
        }
        for item in &list {
            let lower = item.friendly_name.to_ascii_lowercase();
            if lower.contains("cable input") || lower.contains("cable in 16ch") || lower.contains("todesk virtual audio") {
                assert!(
                    !item.safe_for_mute_sink,
                    "live unsafe device {} must be blocked!",
                    item.friendly_name
                );
            }
            if item.is_default {
                assert!(!item.safe_for_mute_sink, "current default speaker must not be selectable as mute sink");
            }
        }
    }
}
