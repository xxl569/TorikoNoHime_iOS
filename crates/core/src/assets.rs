//! 纯 Rust 图像解码、SP_/CGW 内存合图与 96 MiB 解码字节 LRU 缓存管线
//!
//! 遵循架构红线：
//! 1. LRU 严格按解码后 RGBA8/Gray8 字节计账，上限 <= 96 MiB；
//! 2. 518 张 CGW 差异补丁在 Rust 内存中直接合入 CG 底图整张输出，杜绝边缘渗色与 GPU 掉帧；
//! 3. SP_ 全身底图与 5 角色面部表情差分在 Rust 内存中按 Tight-Trim + 实证偏移合成为单张 RGBA8；
//! 4. 20 张灰度遮罩图走纯 Rust 无损 PNG 解码，输出 800x600 Gray8。

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::archive::{decode_mask_png, decode_webp, TnhPak};

/// CPU+GPU 联合 LRU 解码后字节预算上限：96 MiB
pub const DEFAULT_LRU_BUDGET_BYTES: usize = 96 * 1024 * 1024;

/// 逻辑舞台画布尺寸
pub const STAGE_WIDTH: u32 = 800;
pub const STAGE_HEIGHT: u32 = 600;

#[derive(Debug, Clone)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl RgbaImage {
    pub fn byte_size(&self) -> usize {
        self.pixels.len()
    }
}

#[derive(Debug, Clone)]
pub struct GrayImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl GrayImage {
    pub fn byte_size(&self) -> usize {
        self.pixels.len()
    }
}

#[derive(Debug, Clone)]
pub enum CachedAsset {
    Rgba(Arc<RgbaImage>),
    Gray(Arc<GrayImage>),
}

impl CachedAsset {
    pub fn byte_size(&self) -> usize {
        match self {
            Self::Rgba(img) => img.byte_size(),
            Self::Gray(img) => img.byte_size(),
        }
    }
}

/// 严格按解码后像素字节计账的 LRU 缓存
pub struct DecodedLruCache {
    budget_bytes: usize,
    used_bytes: usize,
    map: HashMap<String, CachedAsset>,
    order: VecDeque<String>,
}

impl DecodedLruCache {
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            budget_bytes,
            used_bytes: 0,
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    pub fn budget_bytes(&self) -> usize {
        self.budget_bytes
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn get(&mut self, key: &str) -> Option<CachedAsset> {
        let val = self.map.get(key)?.clone();
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
        }
        self.order.push_back(key.to_string());
        Some(val)
    }

    pub fn insert(&mut self, key: String, val: CachedAsset) {
        let sz = val.byte_size();
        if let Some(old) = self.map.remove(&key) {
            self.used_bytes = self.used_bytes.saturating_sub(old.byte_size());
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
        }
        while self.used_bytes + sz > self.budget_bytes {
            let Some(oldest_key) = self.order.pop_front() else {
                break;
            };
            if let Some(evicted) = self.map.remove(&oldest_key) {
                self.used_bytes = self.used_bytes.saturating_sub(evicted.byte_size());
            }
        }
        if sz <= self.budget_bytes {
            self.used_bytes += sz;
            self.order.push_back(key.clone());
            self.map.insert(key, val);
        }
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.used_bytes = 0;
    }
}

// ============================================================================
// 元数据结构（与 Batch 2A build_byoa_assets.py 输出 1:1 对齐）
// ============================================================================
#[derive(Debug, Clone, Deserialize)]
pub struct BgMeta {
    pub idx: usize,
    pub key: String,
    pub w: u32,
    pub h: u32,
    pub is_mask: bool,
    pub is_scroll: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CgwPatchMeta {
    pub cgw_name: String,
    pub identical: bool,
    pub patch_key: Option<String>,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub orig_w: u32,
    pub orig_h: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SpMeta {
    pub idx: usize,
    pub key: String,
    pub orig_w: u32,
    pub orig_h: u32,
    pub trim_x: u32,
    pub trim_y: u32,
    pub trim_w: u32,
    pub trim_h: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SpFaceCoord {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub bases: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApsPattern {
    pub name: String,
    pub loop_flag: u16,
    pub seq: Vec<i32>,
    pub cells: Vec<[i32; 7]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApsMeta {
    pub num_src: u16,
    pub patterns: Vec<ApsPatternRaw>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApsPatternRaw {
    pub name: String,
    #[serde(rename = "loop")]
    pub loop_flag: u16,
    pub seq: Vec<i32>,
    pub cells: Vec<Vec<i32>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartsMeta {
    pub idx: usize,
    pub key: String,
    pub w: u32,
    pub h: u32,
    pub src_fmt: String,
    pub has_alpha: bool,
    pub aps: Option<ApsMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FontMeta {
    pub output_filename: String,
    pub units_per_em: u32,
    pub ascent: i32,
    pub descent: i32,
    pub line_gap: i32,
    pub recommended_line_height_ratio: f32,
}

/// 将 RGB8/RGBA8 解码结果统一转为 RGBA8
fn to_rgba8(width: u32, height: u32, has_alpha: bool, raw: Vec<u8>) -> Result<RgbaImage> {
    let pixel_cnt = (width as usize) * (height as usize);
    if has_alpha {
        if raw.len() != pixel_cnt * 4 {
            bail!("RGBA8 字节长度不匹配: {} != {}", raw.len(), pixel_cnt * 4);
        }
        return Ok(RgbaImage {
            width,
            height,
            pixels: raw,
        });
    }
    if raw.len() != pixel_cnt * 3 {
        bail!("RGB8 字节长度不匹配: {} != {}", raw.len(), pixel_cnt * 3);
    }
    let mut out = Vec::with_capacity(pixel_cnt * 4);
    for px in raw.chunks_exact(3) {
        out.extend_from_slice(&[px[0], px[1], px[2], 255]);
    }
    Ok(RgbaImage {
        width,
        height,
        pixels: out,
    })
}

/// 解析脚本立绘短码（如 `elea002` / `rid0001`）为 `(角色日文名, 底图文件名, 可选表情补丁文件名)`
pub fn resolve_sp_code(code: &str) -> Option<(&'static str, String, Option<String>)> {
    let trimmed = code.trim().trim_end_matches(".sp_");
    let low = trimmed.to_ascii_lowercase();

    // 兼容直接传入日文全名（如 `リディア0001`）
    for &jp in &["リディア", "ヒルダ", "エレノア", "ノーラ", "エリオット"] {
        if let Some(rest) = trimmed.strip_prefix(jp) {
            if rest == "0000" || rest == "a000" {
                return Some((jp, format!("{jp}{rest}.sp_"), None));
            }
            if let Some(num) = rest.strip_prefix('a') {
                let face = format!("{jp}{:0>4}.sp_", num);
                return Some((jp, format!("{jp}a000.sp_"), Some(face)));
            }
            let face = format!("{jp}{:0>4}.sp_", rest);
            return Some((jp, format!("{jp}0000.sp_"), Some(face)));
        }
    }

    if low.len() < 6 {
        return None;
    }
    let (prefix, rest) = low.split_at(3);
    let jp = match prefix {
        "rid" => "リディア",
        "hil" => "ヒルダ",
        "ele" => "エレノア",
        "nor" => "ノーラ",
        "eri" => "エリオット",
        _ => return None,
    };
    let (alt, num_str) = if let Some(r) = rest.strip_prefix('a') {
        (true, r)
    } else {
        (false, rest)
    };
    if num_str.is_empty() || !num_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let base = if alt {
        format!("{jp}a000.sp_")
    } else {
        format!("{jp}0000.sp_")
    };
    let padded = format!("{num_str:0>4}");
    let face = if padded == "0000" {
        None
    } else {
        Some(format!("{jp}{padded}.sp_"))
    };
    Some((jp, base, face))
}

/// 根据语音文件名映射至 PC 原版 6 组角色独立语音开关索引
///
/// `0=リディア`, `1=ヒルダ`, `2=エレノア`, `3=ノーラ`, `4=他男(エリオット等)`, `5=他女`
pub fn voice_char_group(voice_name: &str) -> usize {
    let low = voice_name.trim().to_ascii_lowercase();
    if low.starts_with("rid") {
        0
    } else if low.starts_with("hil") {
        1
    } else if low.starts_with("ele") {
        2
    } else if low.starts_with("nor") {
        3
    } else if low.starts_with("eri") {
        4
    } else {
        5
    }
}

/// 资产管理器（线程安全 LRU + 纯 Rust 内存合图 + 音频零拷贝读取）
pub struct AssetManager {
    pak: Arc<TnhPak>,
    pub bg_meta: HashMap<String, BgMeta>,
    pub cgw_patches: HashMap<String, CgwPatchMeta>,
    pub sp_meta: HashMap<String, SpMeta>,
    pub sp_face_coords: HashMap<String, SpFaceCoord>,
    pub parts_meta: HashMap<String, PartsMeta>,
    pub font_meta: FontMeta,
    lru: Mutex<DecodedLruCache>,
}

impl AssetManager {
    pub fn new(pak: Arc<TnhPak>, lru_budget_bytes: usize) -> Result<Self> {
        let bg_meta: HashMap<String, BgMeta> =
            serde_json::from_slice(pak.read_bytes("meta/bg_meta.json")?)
                .context("解析 bg_meta.json 失败")?;
        let cgw_patches: HashMap<String, CgwPatchMeta> =
            serde_json::from_slice(pak.read_bytes("meta/cgw_patches.json")?)
                .context("解析 cgw_patches.json 失败")?;
        let sp_meta: HashMap<String, SpMeta> =
            serde_json::from_slice(pak.read_bytes("meta/sp_meta.json")?)
                .context("解析 sp_meta.json 失败")?;
        let sp_face_coords: HashMap<String, SpFaceCoord> =
            serde_json::from_slice(pak.read_bytes("meta/sp_face_coords.json")?)
                .context("解析 sp_face_coords.json 失败")?;
        let parts_meta: HashMap<String, PartsMeta> =
            serde_json::from_slice(pak.read_bytes("meta/parts_meta.json")?)
                .context("解析 parts_meta.json 失败")?;
        let font_meta: FontMeta =
            serde_json::from_slice(pak.read_bytes("meta/font_meta.json")?)
                .context("解析 font_meta.json 失败")?;

        Ok(Self {
            pak,
            bg_meta,
            cgw_patches,
            sp_meta,
            sp_face_coords,
            parts_meta,
            font_meta,
            lru: Mutex::new(DecodedLruCache::new(lru_budget_bytes)),
        })
    }

    pub fn pak(&self) -> &TnhPak {
        &self.pak
    }

    pub fn lru_used_bytes(&self) -> usize {
        self.lru.lock().map(|c| c.used_bytes()).unwrap_or(0)
    }

    pub fn lru_budget_bytes(&self) -> usize {
        self.lru.lock().map(|c| c.budget_bytes()).unwrap_or(0)
    }

    pub fn clear_cache(&self) {
        if let Ok(mut c) = self.lru.lock() {
            c.clear();
        }
    }

    /// 加载背景图 (`BG_`) 为 RGBA8（含 4 张竖向滚动长图）
    pub fn get_bg_rgba(&self, name: &str) -> Result<Arc<RgbaImage>> {
        let file = if name.ends_with(".bg_") {
            name.to_string()
        } else {
            format!("{name}.bg_")
        };
        let cache_key = format!("bg:{file}");
        if let Ok(mut c) = self.lru.lock() {
            if let Some(CachedAsset::Rgba(img)) = c.get(&cache_key) {
                return Ok(img);
            }
        }
        let pak_key = format!("bg/{file}");
        let raw = self.pak.read_bytes(&pak_key)?;
        let dec = decode_webp(raw).with_context(|| format!("解码 BG WebP 失败: {pak_key}"))?;
        let img = Arc::new(to_rgba8(dec.width, dec.height, dec.has_alpha, dec.pixels)?);
        if let Ok(mut c) = self.lru.lock() {
            c.insert(cache_key, CachedAsset::Rgba(img.clone()));
        }
        Ok(img)
    }

    /// 加载 8-bit 灰度无损转场遮罩图 (`800x600` Gray8)
    pub fn get_mask_gray8(&self, name: &str) -> Result<Arc<GrayImage>> {
        let file = if name.ends_with(".bg_") {
            name.to_string()
        } else {
            format!("{name}.bg_")
        };
        let cache_key = format!("mask:{file}");
        if let Ok(mut c) = self.lru.lock() {
            if let Some(CachedAsset::Gray(img)) = c.get(&cache_key) {
                return Ok(img);
            }
        }
        let pak_key = format!("bg/{file}");
        let raw = self.pak.read_bytes(&pak_key)?;
        let dec = decode_mask_png(raw).with_context(|| format!("解码遮罩 PNG 失败: {pak_key}"))?;
        let img = Arc::new(GrayImage {
            width: dec.width,
            height: dec.height,
            pixels: dec.pixels,
        });
        if let Ok(mut c) = self.lru.lock() {
            c.insert(cache_key, CachedAsset::Gray(img.clone()));
        }
        Ok(img)
    }

    /// 加载事件 CG；当 `use_cgw == true` 且存在白雾差异补丁时，在 Rust 内存中直接合成补丁整张输出
    pub fn get_cg_rgba(&self, name: &str, use_cgw: bool) -> Result<Arc<RgbaImage>> {
        let file = if name.ends_with(".cg_") {
            name.to_string()
        } else {
            format!("{name}.cg_")
        };
        let patch_meta = self.cgw_patches.get(&file);
        let need_patch = use_cgw && patch_meta.map(|m| !m.identical).unwrap_or(false);

        let cache_key = if need_patch {
            format!("cgw:{file}")
        } else {
            format!("cg:{file}")
        };
        if let Ok(mut c) = self.lru.lock() {
            if let Some(CachedAsset::Rgba(img)) = c.get(&cache_key) {
                return Ok(img);
            }
        }

        let pak_key = format!("cg/{file}");
        let dec_base = decode_webp(self.pak.read_bytes(&pak_key)?)
            .with_context(|| format!("解码 CG 失败: {pak_key}"))?;
        let mut base = to_rgba8(
            dec_base.width,
            dec_base.height,
            dec_base.has_alpha,
            dec_base.pixels,
        )?;

        if need_patch {
            if let Some(pm) = patch_meta {
                if let Some(ref pkey) = pm.patch_key {
                    let dec_patch = decode_webp(self.pak.read_bytes(pkey)?)
                        .with_context(|| format!("解码 CGW 补丁失败: {pkey}"))?;
                    let patch = to_rgba8(
                        dec_patch.width,
                        dec_patch.height,
                        dec_patch.has_alpha,
                        dec_patch.pixels,
                    )?;
                    // 内存逐行块拷贝，将 Tight-BBox 白雾补丁精确合入底图
                    let bw = base.width as usize;
                    let pw = patch.width as usize;
                    let ph = patch.height as usize;
                    let ox = pm.x as usize;
                    let oy = pm.y as usize;
                    for row in 0..ph {
                        let dst_start = ((oy + row) * bw + ox) * 4;
                        let src_start = (row * pw) * 4;
                        let row_bytes = pw * 4;
                        base.pixels[dst_start..dst_start + row_bytes]
                            .copy_from_slice(&patch.pixels[src_start..src_start + row_bytes]);
                    }
                }
            }
        }

        let img = Arc::new(base);
        if let Ok(mut c) = self.lru.lock() {
            c.insert(cache_key, CachedAsset::Rgba(img.clone()));
        }
        Ok(img)
    }

    /// 在 Rust 内存中将 `SP_` 身体底图 + 角色面部表情差分合成为单张 `800×600` RGBA8
    pub fn get_sp_rgba(&self, code: &str) -> Result<Arc<RgbaImage>> {
        let cache_key = format!("sp:{}", code.trim().to_ascii_lowercase());
        if let Ok(mut c) = self.lru.lock() {
            if let Some(CachedAsset::Rgba(img)) = c.get(&cache_key) {
                return Ok(img);
            }
        }

        let (jp_char, base_file, face_file_opt) = resolve_sp_code(code)
            .ok_or_else(|| anyhow!("无法解析立绘代码: {code}"))?;

        let base_meta = self
            .sp_meta
            .get(&base_file)
            .ok_or_else(|| anyhow!("找不到立绘底图元数据: {base_file}"))?;
        let base_dec = decode_webp(self.pak.read_bytes(&base_meta.key)?)
            .with_context(|| format!("解码立绘底图失败: {}", base_meta.key))?;
        let base_trimmed = to_rgba8(
            base_dec.width,
            base_dec.height,
            base_dec.has_alpha,
            base_dec.pixels,
        )?;

        let canvas_w = base_meta.orig_w as usize;
        let canvas_h = base_meta.orig_h as usize;
        let mut canvas = vec![0u8; canvas_w * canvas_h * 4];

        // 1. 按 Tight-Trim 偏移还原底图至原 800x600 画布
        blit_overwrite(
            &mut canvas,
            canvas_w,
            canvas_h,
            &base_trimmed.pixels,
            base_trimmed.width as usize,
            base_trimmed.height as usize,
            base_meta.trim_x as usize,
            base_meta.trim_y as usize,
        );

        // 2. 若含面部表情差分，按实证角色坐标 + 补丁 Tight-Trim 偏移直接合入内存画布
        if let Some(face_file) = face_file_opt {
            let face_meta = self
                .sp_meta
                .get(&face_file)
                .ok_or_else(|| anyhow!("找不到面部差分元数据: {face_file}"))?;
            let face_coord = self
                .sp_face_coords
                .get(jp_char)
                .ok_or_else(|| anyhow!("找不到角色面部坐标: {jp_char}"))?;
            let face_dec = decode_webp(self.pak.read_bytes(&face_meta.key)?)
                .with_context(|| format!("解码面部差分失败: {}", face_meta.key))?;
            let face_trimmed = to_rgba8(
                face_dec.width,
                face_dec.height,
                face_dec.has_alpha,
                face_dec.pixels,
            )?;

            let dst_x = (face_coord.x + face_meta.trim_x) as usize;
            let dst_y = (face_coord.y + face_meta.trim_y) as usize;
            blit_source_over(
                &mut canvas,
                canvas_w,
                canvas_h,
                &face_trimmed.pixels,
                face_trimmed.width as usize,
                face_trimmed.height as usize,
                dst_x,
                dst_y,
            );
        }

        let img = Arc::new(RgbaImage {
            width: canvas_w as u32,
            height: canvas_h as u32,
            pixels: canvas,
        });
        if let Ok(mut c) = self.lru.lock() {
            c.insert(cache_key, CachedAsset::Rgba(img.clone()));
        }
        Ok(img)
    }

    /// 加载 `PARTS` 部件图像（无裁剪原尺寸无损 WebP -> RGBA8）
    pub fn get_parts_rgba(&self, name: &str) -> Result<Arc<RgbaImage>> {
        let clean = normalize_parts_name(name);
        let cache_key = format!("parts:{clean}");
        if let Ok(mut c) = self.lru.lock() {
            if let Some(CachedAsset::Rgba(img)) = c.get(&cache_key) {
                return Ok(img);
            }
        }
        let pak_key = format!("parts/{clean}");
        let dec = decode_webp(self.pak.read_bytes(&pak_key)?)
            .with_context(|| format!("解码 PARTS 失败: {pak_key}"))?;
        let img = Arc::new(to_rgba8(dec.width, dec.height, dec.has_alpha, dec.pixels)?);
        if let Ok(mut c) = self.lru.lock() {
            c.insert(cache_key, CachedAsset::Rgba(img.clone()));
        }
        Ok(img)
    }

    pub fn get_parts_meta(&self, name: &str) -> Option<&PartsMeta> {
        let clean = normalize_parts_name(name);
        self.parts_meta.get(&clean)
    }

    /// 读取内嵌子集字体字节
    pub fn get_font_bytes(&self) -> Result<&[u8]> {
        let key = format!("font/{}", self.font_meta.output_filename);
        self.pak.read_bytes(&key)
    }

    /// 零拷贝读取 BGM Ogg Vorbis
    pub fn get_bgm_ogg(&self, name: &str) -> Result<&[u8]> {
        let file = if name.ends_with(".bgm") {
            name.to_string()
        } else {
            format!("{name}.bgm")
        };
        self.pak.read_bytes(&format!("bgm/{file}"))
    }

    /// 零拷贝读取 SE Ogg Vorbis (`WAV.ARC`)
    pub fn get_se_ogg(&self, name: &str) -> Result<&[u8]> {
        let file = if name.ends_with(".wav") {
            name.to_string()
        } else {
            format!("{name}.wav")
        };
        self.pak.read_bytes(&format!("wav/{file}"))
    }

    /// 零拷贝读取语音 Ogg Vorbis（自动映射 `.voi` -> `vo1/*.vo1` 或 `vo2/*.vo2`）
    pub fn get_voice_ogg(&self, voice_name: &str) -> Result<&[u8]> {
        let stem = voice_name
            .trim()
            .trim_end_matches(".voi")
            .trim_end_matches(".vo1")
            .trim_end_matches(".vo2");
        let k1 = format!("vo1/{stem}.vo1");
        if let Some(entry) = self.pak.get_entry(&k1) {
            return Ok(self.pak.slice(entry));
        }
        let k2 = format!("vo2/{stem}.vo2");
        if let Some(entry) = self.pak.get_entry(&k2) {
            return Ok(self.pak.slice(entry));
        }
        bail!("未找到语音条目: {voice_name} (已查找 {k1}, {k2})")
    }
}

pub fn normalize_parts_name(name: &str) -> String {
    let stripped = name
        .trim()
        .replace('\\', "/")
        .trim_start_matches("parts/")
        .trim_start_matches("PARTS/")
        .to_string();
    let base = stripped
        .trim_end_matches(".aps")
        .trim_end_matches(".APS")
        .trim_end_matches(".parts")
        .trim_end_matches(".PARTS");
    format!("{base}.parts")
}

fn blit_overwrite(
    dst: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    src: &[u8],
    src_w: usize,
    src_h: usize,
    ox: usize,
    oy: usize,
) {
    let max_y = src_h.min(dst_h.saturating_sub(oy));
    let max_x = src_w.min(dst_w.saturating_sub(ox));
    for y in 0..max_y {
        let d0 = ((oy + y) * dst_w + ox) * 4;
        let s0 = (y * src_w) * 4;
        dst[d0..d0 + max_x * 4].copy_from_slice(&src[s0..s0 + max_x * 4]);
    }
}

fn blit_source_over(
    dst: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    src: &[u8],
    src_w: usize,
    src_h: usize,
    ox: usize,
    oy: usize,
) {
    let max_y = src_h.min(dst_h.saturating_sub(oy));
    let max_x = src_w.min(dst_w.saturating_sub(ox));
    for y in 0..max_y {
        for x in 0..max_x {
            let si = (y * src_w + x) * 4;
            let sa = src[si + 3] as u32;
            if sa == 0 {
                continue;
            }
            let di = ((oy + y) * dst_w + (ox + x)) * 4;
            if sa == 255 {
                dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
            } else {
                let da = dst[di + 3] as u32;
                let inv_sa = 255 - sa;
                let out_a = sa + (da * inv_sa + 127) / 255;
                if out_a == 0 {
                    dst[di..di + 4].fill(0);
                } else {
                    for c in 0..3 {
                        let sc = src[si + c] as u32;
                        let dc = dst[di + c] as u32;
                        let num = sc * sa * 255 + dc * da * inv_sa;
                        dst[di + c] = ((num + out_a * 127) / (out_a * 255)).min(255) as u8;
                    }
                    dst[di + 3] = out_a.min(255) as u8;
                }
            }
        }
    }
}
