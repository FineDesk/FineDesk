use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;

use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

use crate::model::{GpuAdapterInfo, GpuVendor};

fn classify_gpu_capabilities(vendor: GpuVendor, name: &str) -> (bool, bool, bool, String) {
    let upper = name.to_uppercase();
    match vendor {
        GpuVendor::Nvidia => {
            let is_rtx_30_40_50 = upper.contains("RTX 30")
                || upper.contains("RTX 40")
                || upper.contains("RTX 50")
                || upper.contains("RTX A")
                || upper.contains("RTX 2000 ADA")
                || upper.contains("RTX 4000 ADA")
                || upper.contains("RTX 5000 ADA")
                || upper.contains("RTX 6000 ADA")
                || upper.contains("L40")
                || upper.contains("L4");
            let is_turing_or_pascal = upper.contains("RTX 20")
                || upper.contains("GTX 16")
                || upper.contains("GTX 10")
                || upper.contains("QUADRO RTX")
                || upper.contains("QUADRO P")
                || upper.contains("T1000")
                || upper.contains("T2000");

            let supports_nvenc = !upper.contains("GT 1030") && !upper.contains("MX");
            let supports_hevc_444_decode = is_rtx_30_40_50 || is_turing_or_pascal || upper.contains("RTX");
            let supports_av1_decode = is_rtx_30_40_50 && !is_turing_or_pascal;

            let note = if supports_av1_decode {
                "NVIDIA Ampere/Ada/Blackwell：支持 NVENC + HEVC 4:4:4 + AV1 硬解".into()
            } else if supports_hevc_444_decode {
                "NVIDIA Pascal/Turing（如 RTX 20 系）：支持 HEVC 4:4:4 硬解，不支持 AV1 硬解（FineDesk 自动屏蔽 AV1）".into()
            } else {
                "NVIDIA 较早期显卡：建议验证 HEVC 4:4:4 硬解并禁用 AV1".into()
            };
            (supports_nvenc, supports_hevc_444_decode, supports_av1_decode, note)
        }
        GpuVendor::Intel => {
            let supports_av1 = upper.contains("ARC")
                || upper.contains("IRIS XE")
                || upper.contains("UHD GRAPHICS 7")
                || upper.contains("CORE ULTRA");
            let supports_hevc_444 = supports_av1 || upper.contains("UHD");
            let note = if supports_av1 {
                "Intel Xe/Arc：支持 QSV 与 HEVC 4:4:4 / AV1 硬解".into()
            } else {
                "Intel 核显：支持 QSV，建议优先 HEVC".into()
            };
            (false, supports_hevc_444, supports_av1, note)
        }
        GpuVendor::Amd => {
            let supports_av1 = upper.contains("RX 6")
                || upper.contains("RX 7")
                || upper.contains("RX 8")
                || upper.contains("RX 9")
                || upper.contains("RADEON 780M")
                || upper.contains("RADEON 880M")
                || upper.contains("RADEON 890M");
            let note = "AMD GPU：支持 AMF；部分型号 HEVC 4:4:4 硬解受限，建议实测确认".into();
            (false, false, supports_av1, note)
        }
        GpuVendor::MicrosoftBasic => (
            false,
            false,
            false,
            "Microsoft 基础软件渲染器（跳过硬件编解码）".into(),
        ),
        GpuVendor::Unknown => (false, false, false, "未知显卡厂商".into()),
    }
}

pub fn probe_gpus() -> Vec<GpuAdapterInfo> {
    let mut gpus: Vec<GpuAdapterInfo> = Vec::new();
    let mut seen_luids = std::collections::HashSet::<(i32, u32)>::new();
    let mut seen_fingerprints = std::collections::HashSet::<(u32, u32, String, u64)>::new();

    let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
        Ok(f) => f,
        Err(_) => return gpus,
    };

    let mut idx = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(idx) } {
        idx += 1;
        if let Ok(desc) = unsafe { adapter.GetDesc1() } {
            let luid_key = (desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart);
            if !seen_luids.insert(luid_key) {
                continue;
            }

            let len = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let name = OsString::from_wide(&desc.Description[..len])
                .to_string_lossy()
                .trim()
                .to_string();
            let vram_mb = (desc.DedicatedVideoMemory as u64) / (1024 * 1024);

            // Deduplicate identical physical GPU reported across multiple outputs/virtual LUIDs
            let fingerprint = (desc.VendorId, desc.DeviceId, name.clone(), vram_mb);
            if !seen_fingerprints.insert(fingerprint) {
                continue;
            }

            let vendor = match desc.VendorId {
                0x10DE => GpuVendor::Nvidia,
                0x8086 => GpuVendor::Intel,
                0x1002 | 0x1022 => GpuVendor::Amd,
                0x1414 => GpuVendor::MicrosoftBasic,
                _ => GpuVendor::Unknown,
            };

            let (supports_nvenc, supports_hevc_444_decode, supports_av1_decode, capability_note) =
                classify_gpu_capabilities(vendor, &name);

            gpus.push(GpuAdapterInfo {
                name,
                vendor,
                vendor_id: desc.VendorId,
                device_id: desc.DeviceId,
                dedicated_vram_mb: vram_mb,
                supports_nvenc,
                supports_hevc_444_decode,
                supports_av1_decode,
                capability_note,
            });
        }
    }

    gpus
}
