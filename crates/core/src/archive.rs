//! `.tnhpak` v1 零拷贝只读 BYOA 资产包解析器与纯 Rust 图像解码器

use std::collections::HashMap;
use std::fs::File;
use std::io::Cursor;
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use memmap2::Mmap;
use serde::{Deserialize, Serialize};

pub const TNHPAK_MAGIC: &[u8; 8] = b"TNHPAK01";
pub const TNHPAK_VERSION: u32 = 1;

/// 资产条目类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum EntryKind {
    Raw = 0,
    WebP = 1,
    MaskPng = 2,
    Ogg = 3,
    Json = 4,
    Font = 5,
}

impl EntryKind {
    pub fn from_u8(v: u8) -> Result<Self> {
        match v {
            0 => Ok(Self::Raw),
            1 => Ok(Self::WebP),
            2 => Ok(Self::MaskPng),
            3 => Ok(Self::Ogg),
            4 => Ok(Self::Json),
            5 => Ok(Self::Font),
            _ => bail!("未知的 EntryKind 值: {v}"),
        }
    }
}

/// 资产条目元信息
#[derive(Debug, Clone)]
pub struct PakEntry {
    pub key: String,
    pub kind: EntryKind,
    pub flags: u8,
    pub offset: u64,
    pub size: u64,
    pub crc32: u32,
    pub orig_w: u16,
    pub orig_h: u16,
}

impl PakEntry {
    pub fn is_lossless(&self) -> bool {
        (self.flags & 0x01) != 0
    }
    pub fn has_alpha(&self) -> bool {
        (self.flags & 0x02) != 0
    }
    pub fn is_trimmed(&self) -> bool {
        (self.flags & 0x04) != 0
    }
}

/// 零拷贝只读 `.tnhpak` 封包句柄
pub struct TnhPak {
    mmap: Mmap,
    entries: Vec<PakEntry>,
    exact_index: HashMap<String, usize>,
    lower_index: HashMap<String, usize>,
}

impl TnhPak {
    /// 打开并验证 `.tnhpak` 头部与索引区
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let path_ref = path.as_ref();
        let file = File::open(path_ref)
            .with_context(|| format!("无法打开资产包: {}", path_ref.display()))?;
        // 安全性：BYOA 包在运行时为只读映射
        let mmap = unsafe { Mmap::map(&file) }
            .with_context(|| format!("mmap 映射失败: {}", path_ref.display()))?;

        if mmap.len() < 32 {
            bail!("资产包文件过短: {} 字节", mmap.len());
        }
        if &mmap[0..8] != TNHPAK_MAGIC {
            bail!("资产包魔数不匹配: {:?}", &mmap[0..8]);
        }

        let version = u32::from_le_bytes(mmap[8..12].try_into()?);
        if version != TNHPAK_VERSION {
            bail!("不支持的资产包版本: {version} (期望 {TNHPAK_VERSION})");
        }
        let entry_count = u32::from_le_bytes(mmap[12..16].try_into()?) as usize;
        let index_offset = u64::from_le_bytes(mmap[16..24].try_into()?) as usize;
        let index_size = u64::from_le_bytes(mmap[24..32].try_into()?) as usize;

        if index_offset
            .checked_add(index_size)
            .ok_or_else(|| anyhow!("索引区偏移溢出"))?
            != mmap.len()
        {
            bail!(
                "索引区边界与文件总长不闭合: offset={index_offset} + size={index_size} != len={}",
                mmap.len()
            );
        }

        let mut cursor = index_offset;
        let index_end = mmap.len();
        let mut entries = Vec::with_capacity(entry_count);
        let mut exact_index = HashMap::with_capacity(entry_count);
        let mut lower_index = HashMap::with_capacity(entry_count);

        for i in 0..entry_count {
            if cursor + 32 > index_end {
                bail!("索引区在第 {i} 条意外截断");
            }
            let kind = EntryKind::from_u8(mmap[cursor])?;
            let flags = mmap[cursor + 1];
            // bytes [cursor+2..cursor+4] reserved
            let key_len = u32::from_le_bytes(mmap[cursor + 4..cursor + 8].try_into()?) as usize;
            let offset = u64::from_le_bytes(mmap[cursor + 8..cursor + 16].try_into()?);
            let size = u64::from_le_bytes(mmap[cursor + 16..cursor + 24].try_into()?);
            let crc32 = u32::from_le_bytes(mmap[cursor + 24..cursor + 28].try_into()?);
            let orig_w = u16::from_le_bytes(mmap[cursor + 28..cursor + 30].try_into()?);
            let orig_h = u16::from_le_bytes(mmap[cursor + 30..cursor + 32].try_into()?);
            cursor += 32;

            if cursor + key_len > index_end {
                bail!("索引区第 {i} 条键名越界");
            }
            let key = std::str::from_utf8(&mmap[cursor..cursor + key_len])
                .with_context(|| format!("第 {i} 条键名非合法 UTF-8"))?
                .to_string();
            cursor += key_len;

            let end = offset
                .checked_add(size)
                .ok_or_else(|| anyhow!("第 {i} 条数据区偏移溢出"))?;
            if end as usize > index_offset {
                bail!(
                    "第 {i} 条 ({key}) 数据区越界覆盖索引区: end={end} > index_offset={index_offset}"
                );
            }

            let idx = entries.len();
            exact_index.insert(key.clone(), idx);
            lower_index.insert(key.to_ascii_lowercase(), idx);
            entries.push(PakEntry {
                key,
                kind,
                flags,
                offset,
                size,
                crc32,
                orig_w,
                orig_h,
            });
        }

        if cursor != index_end {
            bail!("索引区解析结束后残留 {} 字节", index_end - cursor);
        }

        Ok(Self {
            mmap,
            entries,
            exact_index,
            lower_index,
        })
    }

    pub fn entries(&self) -> &[PakEntry] {
        &self.entries
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn get_entry(&self, key: &str) -> Option<&PakEntry> {
        if let Some(&idx) = self.exact_index.get(key) {
            return Some(&self.entries[idx]);
        }
        let lower = key.to_ascii_lowercase();
        self.lower_index.get(&lower).map(|&idx| &self.entries[idx])
    }

    /// 零拷贝读取条目字节切片
    pub fn slice(&self, entry: &PakEntry) -> &[u8] {
        let start = entry.offset as usize;
        let end = start + entry.size as usize;
        &self.mmap[start..end]
    }

    /// 按键名读取零拷贝切片
    pub fn read_bytes(&self, key: &str) -> Result<&[u8]> {
        let entry = self
            .get_entry(key)
            .ok_or_else(|| anyhow!("资产包中未找到条目: {key}"))?;
        Ok(self.slice(entry))
    }
}

/// 纯 Rust 解码后的图像像素数据（RGBA8 或 Gray8）
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub has_alpha: bool,
    pub pixels: Vec<u8>,
}

/// 使用纯 Rust `image-webp` 解码 WebP 为 RGB8 或 RGBA8
pub fn decode_webp(bytes: &[u8]) -> Result<DecodedImage> {
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(bytes))
        .map_err(|e| anyhow!("image-webp 打开失败: {e:?}"))?;
    let (width, height) = decoder.dimensions();
    let has_alpha = decoder.has_alpha();
    let buf_size = decoder
        .output_buffer_size()
        .ok_or_else(|| anyhow!("image-webp 计算输出缓冲大小溢出"))?;
    let mut pixels = vec![0u8; buf_size];
    decoder
        .read_image(&mut pixels)
        .map_err(|e| anyhow!("image-webp 解码失败: {e:?}"))?;
    Ok(DecodedImage {
        width,
        height,
        has_alpha,
        pixels,
    })
}

/// 使用纯 Rust `png` 解码 8-bit 灰度无损遮罩图
pub fn decode_mask_png(bytes: &[u8]) -> Result<DecodedImage> {
    let decoder = png::Decoder::new(Cursor::new(bytes));
    let mut reader = decoder
        .read_info()
        .map_err(|e| anyhow!("png 头部解析失败: {e}"))?;
    let mut pixels = vec![0u8; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut pixels)
        .map_err(|e| anyhow!("png 帧解码失败: {e}"))?;
    pixels.truncate(info.buffer_size());
    Ok(DecodedImage {
        width: info.width,
        height: info.height,
        has_alpha: false,
        pixels,
    })
}
