//! 纯 Rust 多线程全量 `.tnhpak` 资产包扫雷校验工具（Batch 2A 门禁）
//!
//! 并发校验全部条目的 CRC32、纯 Rust `image-webp` 图像解码、无损 PNG 遮罩解码、
//! Ogg Vorbis 头部合法性、双语文本清洗与 100% 对齐断言。

use std::collections::HashMap;
use std::env;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};
use rayon::prelude::*;
use serde::Deserialize;

use gal_core::archive::{decode_mask_png, decode_webp, EntryKind, TnhPak};

#[derive(Deserialize)]
struct BilingualSub {
    flag: u32,
    jp: String,
    cn: String,
}

#[derive(Deserialize)]
struct BilingualEntry {
    ari_idx: u32,
    subs: Vec<BilingualSub>,
}

#[derive(Deserialize)]
struct BilingualPack {
    entry_count: usize,
    sub_count: usize,
    entries: Vec<BilingualEntry>,
}

#[derive(Deserialize)]
struct CgwPatchMeta {
    identical: bool,
    patch_key: Option<String>,
    x: u16,
    y: u16,
    w: u16,
    h: u16,
}

#[derive(Deserialize)]
struct SpMeta {
    orig_w: u16,
    orig_h: u16,
    trim_x: u16,
    trim_y: u16,
    trim_w: u16,
    trim_h: u16,
}

fn main() -> Result<()> {
    let pak_path = env::args()
        .nth(1)
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("用法: verify_pak <toriko.tnhpak>"))?;

    let t0 = Instant::now();
    let pak = TnhPak::open(&pak_path)?;
    println!(
        "[verify_pak] 已挂载 {}: 共 {} 条资产",
        pak_path.display(),
        pak.entry_count()
    );

    let webp_ok = AtomicUsize::new(0);
    let mask_ok = AtomicUsize::new(0);
    let ogg_ok = AtomicUsize::new(0);
    let raw_ok = AtomicUsize::new(0);
    let json_ok = AtomicUsize::new(0);
    let font_ok = AtomicUsize::new(0);

    // 1. 全量多线程并发校验：CRC32 + 纯 Rust 解码
    let errors: Vec<String> = pak
        .entries()
        .par_iter()
        .filter_map(|entry| {
            let data = pak.slice(entry);
            let actual_crc = crc32fast::hash(data);
            if actual_crc != entry.crc32 {
                return Some(format!(
                    "CRC32 校验失败 {}: 期望 {:08x}, 实际 {:08x}",
                    entry.key, entry.crc32, actual_crc
                ));
            }

            match entry.kind {
                EntryKind::WebP => match decode_webp(data) {
                    Ok(img) => {
                        if img.width == 0 || img.height == 0 {
                            return Some(format!("WebP 尺寸非法 {}: {}x{}", entry.key, img.width, img.height));
                        }
                        if !entry.is_trimmed()
                            && entry.orig_w > 0
                            && (img.width as u16 != entry.orig_w || img.height as u16 != entry.orig_h)
                        {
                            return Some(format!(
                                "WebP 尺寸与元数据不符 {}: 解码 {}x{}, 记录 {}x{}",
                                entry.key, img.width, img.height, entry.orig_w, entry.orig_h
                            ));
                        }
                        webp_ok.fetch_add(1, Ordering::Relaxed);
                        None
                    }
                    Err(e) => Some(format!("WebP 解码失败 {}: {e}", entry.key)),
                },
                EntryKind::MaskPng => match decode_mask_png(data) {
                    Ok(img) => {
                        if img.width != 800 || img.height != 600 || img.pixels.len() != 800 * 600 {
                            return Some(format!(
                                "遮罩 PNG 尺寸或通道非 800x600 Gray8 {}: {}x{} len={}",
                                entry.key,
                                img.width,
                                img.height,
                                img.pixels.len()
                            ));
                        }
                        mask_ok.fetch_add(1, Ordering::Relaxed);
                        None
                    }
                    Err(e) => Some(format!("遮罩 PNG 解码失败 {}: {e}", entry.key)),
                },
                EntryKind::Ogg => {
                    if data.len() < 36 || &data[0..4] != b"OggS" {
                        return Some(format!("Ogg 头部非法 {}: len={}", entry.key, data.len()));
                    }
                    if !data[..data.len().min(64)].windows(7).any(|w| w == b"\x01vorbis") {
                        return Some(format!("Ogg 缺少 Vorbis 标识头 {}", entry.key));
                    }
                    ogg_ok.fetch_add(1, Ordering::Relaxed);
                    None
                }
                EntryKind::Raw => {
                    if data.is_empty() {
                        return Some(format!("Raw 条目为空 {}", entry.key));
                    }
                    raw_ok.fetch_add(1, Ordering::Relaxed);
                    None
                }
                EntryKind::Json => {
                    if let Err(e) = serde_json::from_slice::<serde_json::Value>(data) {
                        return Some(format!("JSON 解析失败 {}: {e}", entry.key));
                    }
                    json_ok.fetch_add(1, Ordering::Relaxed);
                    None
                }
                EntryKind::Font => {
                    if data.len() < 1024 {
                        return Some(format!("字体文件异常过小 {}: {} B", entry.key, data.len()));
                    }
                    let tag = &data[0..4];
                    if tag != b"\x00\x01\x00\x00" && tag != b"OTTO" && tag != b"true" {
                        return Some(format!("字体魔数非法 {}: {:?}", entry.key, tag));
                    }
                    font_ok.fetch_add(1, Ordering::Relaxed);
                    None
                }
            }
        })
        .collect();

    if !errors.is_empty() {
        for err in errors.iter().take(20) {
            eprintln!("[ERROR] {err}");
        }
        bail!("资产包并行校验发现 {} 处错误", errors.len());
    }

    // 2. 校验双语文本包 100% 对齐与零污染清洗
    let bilingual_bytes = pak.read_bytes("meta/bilingual_tblstr.json")?;
    let bilingual: BilingualPack =
        serde_json::from_slice(bilingual_bytes).context("解析 bilingual_tblstr.json 失败")?;
    if bilingual.entry_count != 19_623 || bilingual.entries.len() != 19_623 {
        bail!(
            "双语主条目数不匹配: count={}, len={}",
            bilingual.entry_count,
            bilingual.entries.len()
        );
    }
    let mut total_subs = 0usize;
    let mut bad_literal_nl = 0usize;
    let mut bad_ctrl = 0usize;
    let mut bad_trail_space = 0usize;
    for (idx, entry) in bilingual.entries.iter().enumerate() {
        if entry.ari_idx as usize != idx {
            bail!("双语 ari_idx 不连续: 期望 {idx}, 实际 {}", entry.ari_idx);
        }
        for sub in &entry.subs {
            total_subs += 1;
            if sub.jp.contains("\\n") || sub.cn.contains("\\n") {
                bad_literal_nl += 1;
            }
            if sub
                .jp
                .chars()
                .chain(sub.cn.chars())
                .any(|c| (c as u32) < 0x20 && c != '\n')
            {
                bad_ctrl += 1;
            }
            if sub.cn.ends_with(' ') && !sub.jp.ends_with(' ') {
                bad_trail_space += 1;
            }
            if !sub.jp.trim().is_empty() && sub.cn.trim().is_empty() {
                bail!("发现漏翻/空译文: ari_idx={idx}, flag={}, jp={}", sub.flag, sub.jp);
            }
        }
    }
    if total_subs != 31_613 || bilingual.sub_count != 31_613 {
        bail!("双语子记录数不匹配: {total_subs} vs 31613");
    }
    if bad_literal_nl > 0 || bad_ctrl > 0 || bad_trail_space > 0 {
        bail!(
            "双语文本清洗未通过: literal_nl={bad_literal_nl}, ctrl={bad_ctrl}, trail_space={bad_trail_space}"
        );
    }

    // 3. 校验 CGW 补丁与 SP 裁剪元数据一致性
    let cgw_map: HashMap<String, CgwPatchMeta> =
        serde_json::from_slice(pak.read_bytes("meta/cgw_patches.json")?)?;
    if cgw_map.len() != 581 {
        bail!("cgw_patches.json 条目数非 581: {}", cgw_map.len());
    }
    let mut identical_cnt = 0usize;
    let mut patch_cnt = 0usize;
    for (cg_name, meta) in &cgw_map {
        if meta.identical {
            identical_cnt += 1;
        } else {
            patch_cnt += 1;
            let pkey = meta
                .patch_key
                .as_deref()
                .ok_or_else(|| anyhow!("缺失 patch_key: {cg_name}"))?;
            let pentry = pak
                .get_entry(pkey)
                .ok_or_else(|| anyhow!("资产包中缺失 CGW 补丁条目: {pkey}"))?;
            if pentry.orig_w != meta.w || pentry.orig_h != meta.h {
                bail!("CGW 补丁尺寸元数据不一致: {cg_name}");
            }
            if meta.x as u32 + meta.w as u32 > 800 || meta.y as u32 + meta.h as u32 > 600 {
                bail!("CGW 补丁坐标越界 800x600: {cg_name}");
            }
        }
    }
    if identical_cnt != 63 || patch_cnt != 518 {
        bail!("CGW 统计不符预期 (63/518): identical={identical_cnt}, patch={patch_cnt}");
    }

    let sp_map: HashMap<String, SpMeta> =
        serde_json::from_slice(pak.read_bytes("meta/sp_meta.json")?)?;
    if sp_map.len() != 179 {
        bail!("sp_meta.json 条目数非 179: {}", sp_map.len());
    }
    for (sp_name, meta) in &sp_map {
        if meta.trim_x + meta.trim_w > meta.orig_w || meta.trim_y + meta.trim_h > meta.orig_h {
            bail!("SP Tight-Trim 坐标越界: {sp_name}");
        }
    }

    let elapsed = t0.elapsed().as_secs_f64();
    println!(
        "[verify_pak] PASS ({:.2}s) | WebP={} | MaskPNG={} | Ogg={} | Raw(SCR)={} | Json={} | Font={} | Bilingual=19623/31613(0 err) | CGW=63 identical + 518 patches | SP=179",
        elapsed,
        webp_ok.load(Ordering::Relaxed),
        mask_ok.load(Ordering::Relaxed),
        ogg_ok.load(Ordering::Relaxed),
        raw_ok.load(Ordering::Relaxed),
        json_ok.load(Ordering::Relaxed),
        font_ok.load(Ordering::Relaxed),
    );
    Ok(())
}
