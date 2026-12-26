//! `.scr` 字节码脚本解析器（57 条实证 OpCode 穷尽）、`label.scr` 解析器与双语文本库

use std::collections::HashMap;

use anyhow::{anyhow, bail, Context, Result};
use encoding_rs::SHIFT_JIS;
use serde::{Deserialize, Serialize};

use crate::archive::TnhPak;
use crate::tables::GameTables;

pub const SCR_MAGIC: [u8; 8] = [0x01, 0x0C, 0x0D, 0x0A, 0x0C, 0x3B, 0x03, 0x05];

/// 显示语言
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    ZhCn,
    JaJp,
}

impl Default for Language {
    fn default() -> Self {
        Self::ZhCn
    }
}

/// 57 条实证 OpCode 强类型枚举（覆盖全 189 脚本 35,104 条指令，0 未知指令）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpCode {
    SetVar { var_id: u16, val: i32 },                                      // 0x00
    AddVar { var_id: u16, delta: i32 },                                    // 0x01
    Jump { target_pc: u32 },                                               // 0x02
    JumpIfEq { mode: u8, a: i32, b: i32, target_pc: u32 },                 // 0x03
    JumpIfNe { mode: u8, a: i32, b: i32, target_pc: u32 },                 // 0x04
    JumpIfGt { mode: u8, a: i32, b: i32, target_pc: u32 },                 // 0x05
    JumpIfLt { mode: u8, a: i32, b: i32, target_pc: u32 },                 // 0x06
    ChoiceInit,                                                            // 0x09
    ChoiceAdd { choice_val: u8, tblstr_off: u32 },                         // 0x0A
    ChoiceShow { dst_var: i16 },                                           // 0x0B
    ChangeScript { name: String },                                         // 0x0C
    PlayMovie { name: String },                                            // 0x12
    ShowText { spk_off: i32, txt_idx: u32, voice: Option<String> },        // 0x13
    HideMsgWin,                                                            // 0x14
    LoadImage { layer: i8, name: String },                                 // 0x15
    Transition { trans_type: i8, duration_ms: u32 },                       // 0x16
    ClearLayer { layer: i8 },                                              // 0x17
    FadeOutBlack { duration_ms: u32 },                                     // 0x19
    FadeInBlack { duration_ms: u32 },                                      // 0x1A
    InstantBlack,                                                          // 0x1D (test)
    FadeOutWhite { duration_ms: u32 },                                     // 0x1F (test)
    FadeInWhite { duration_ms: u32 },                                      // 0x20 (test)
    FlashWhite,                                                            // 0x21
    ShakeScreen,                                                           // 0x22
    SetSceneMode { mode: i8 },                                             // 0x23
    EndScript,                                                             // 0x27
    DisableMsgUI,                                                          // 0x29
    GotoTitle,                                                             // 0x2A
    SetScriptTag { tag: String },                                          // 0x3D
    RecoCheckExit,                                                         // 0x3F
    UnlockReco,                                                            // 0x47
    RandVar { max_val: i32, dst_var: i16 },                                // 0x4A
    PlayBGM { fmt: u8, loop_mode: u8, name: String },                      // 0x50
    PlaySE { ch: u8, name: String },                                       // 0x52
    StopSE { ch: u8 },                                                     // 0x53
    TuneSystemOp { cat: u8, sub: u8 },                                     // 0x54
    StopBGM,                                                               // 0x55
    Wait { units: u32 },                                                   // 0x57 (units * 100ms)
    LayerColorFilter { layer: i8, r: u8, g: u8, b: u8 },                   // 0x58
    ScrollBG { dir: i8, x0: i16, y0: i16, dist: i16, speed: i16 },         // 0x59
    SetBGPos { x: i16, y: i16 },                                           // 0x5A
    EndFlagOp { cmd: u16 },                                                // 0x5C
    StopVoice,                                                             // 0x5D
    JumpLabelScr { lbl_id: u32, scr_name: String },                        // 0x5E
    FlashColor { r: u8, g: u8, b: u8 },                                    // 0x5F
    FillBackColor { r: u8, g: u8, b: u8 },                                 // 0x60
    LoadPartSprite { slot: u8, x: i16, y: i16, name: String, ext: String }, // 0x62
    MovePartSprite { slot: u8, dur: i16, tx: i16, ty: i16 },               // 0x63 (test)
    WaitPartSprite,                                                        // 0x64
    FreePartSprite { slot: u8 },                                           // 0x65
    FadePartSprite { slot: u8, dur: i16 },                                 // 0x66 (test)
    LongShakeOn,                                                           // 0x68 (test)
    LongShakeOff,                                                          // 0x69 (test)
    SpriteShakeOn { layer: u8 },                                           // 0x6A (test)
    SpriteShakeOff { layer: u8 },                                          // 0x6B (test)
    MarkScrDone { scr_name: Option<String> },                              // 0x6C
    CheckScrDone { scr_name: String },                                     // 0x6D
}

/// 单条带字节偏移的已编译指令
#[derive(Debug, Clone)]
pub struct CompiledInst {
    pub pc: u32,
    pub op: OpCode,
}

/// 已解析的 `.scr` 脚本
#[derive(Debug, Clone)]
pub struct CompiledScript {
    pub name: String,
    pub insts: Vec<CompiledInst>,
    pub pc_to_idx: HashMap<u32, usize>,
}

impl CompiledScript {
    pub fn find_pc(&self, target_pc: u32) -> Result<usize> {
        self.pc_to_idx
            .get(&target_pc)
            .copied()
            .ok_or_else(|| anyhow!("脚本 {} 中找不到目标跳转偏移 0x{:X}", self.name, target_pc))
    }
}

/// 解码 `.scr` 内 `XOR 0xFF` 的 CP932 变长串
fn decode_xor_cp932(raw: &[u8]) -> String {
    let slice = match raw.iter().position(|&b| b == 0) {
        Some(idx) => &raw[..idx],
        None => raw,
    };
    let mut unxored: Vec<u8> = slice.iter().map(|&b| b ^ 0xFF).collect();
    if let Some(nul) = unxored.iter().position(|&b| b == 0) {
        unxored.truncate(nul);
    }
    let (decoded, _, _) = SHIFT_JIS.decode(&unxored);
    decoded.into_owned()
}

/// 解析单个 `.scr` 二进制文件
pub fn parse_scr(name: &str, bytes: &[u8]) -> Result<CompiledScript> {
    if bytes.len() < 12 || bytes[0..8] != SCR_MAGIC {
        bail!("脚本 {name} 头部魔数不匹配或长度不足");
    }
    let body_len = u32::from_le_bytes(bytes[8..12].try_into()?) as usize;
    let body = &bytes[12..];
    if body.len() != body_len {
        bail!("脚本 {name} 长度声明不闭合: body={} vs header={body_len}", body.len());
    }

    let mut pc = 0usize;
    let mut insts = Vec::with_capacity(body.len() / 8 + 4);
    let mut pc_to_idx = HashMap::new();

    while pc < body.len() {
        if pc + 2 > body.len() {
            bail!("脚本 {name} 在 0x{pc:X} 处指令头截断");
        }
        let op_byte = body[pc];
        let flen = body[pc + 1] as usize;
        if flen < 2 || pc + flen > body.len() {
            bail!("脚本 {name} 在 0x{pc:X} (op=0x{op_byte:02X}) flen={flen} 越界");
        }
        let fb = &body[pc..pc + flen];
        let str_base = pc + flen;

        let read_str = |len: usize| -> Result<String> {
            if str_base + len > body.len() {
                bail!("脚本 {name} 在 0x{pc:X} 变长串越界 len={len}");
            }
            Ok(decode_xor_cp932(&body[str_base..str_base + len]))
        };

        let mut extra = 0usize;
        let op = match op_byte {
            0x00 => OpCode::SetVar {
                var_id: u16::from_le_bytes(fb[2..4].try_into()?),
                val: i32::from_le_bytes(fb[4..8].try_into()?),
            },
            0x01 => OpCode::AddVar {
                var_id: u16::from_le_bytes(fb[2..4].try_into()?),
                delta: i32::from_le_bytes(fb[4..8].try_into()?),
            },
            0x02 => OpCode::Jump {
                target_pc: u32::from_le_bytes(fb[4..8].try_into()?),
            },
            0x03 => OpCode::JumpIfEq {
                mode: fb[2],
                a: i32::from_le_bytes(fb[4..8].try_into()?),
                b: i32::from_le_bytes(fb[8..12].try_into()?),
                target_pc: u32::from_le_bytes(fb[12..16].try_into()?),
            },
            0x04 => OpCode::JumpIfNe {
                mode: fb[2],
                a: i32::from_le_bytes(fb[4..8].try_into()?),
                b: i32::from_le_bytes(fb[8..12].try_into()?),
                target_pc: u32::from_le_bytes(fb[12..16].try_into()?),
            },
            0x05 => OpCode::JumpIfGt {
                mode: fb[2],
                a: i32::from_le_bytes(fb[4..8].try_into()?),
                b: i32::from_le_bytes(fb[8..12].try_into()?),
                target_pc: u32::from_le_bytes(fb[12..16].try_into()?),
            },
            0x06 => OpCode::JumpIfLt {
                mode: fb[2],
                a: i32::from_le_bytes(fb[4..8].try_into()?),
                b: i32::from_le_bytes(fb[8..12].try_into()?),
                target_pc: u32::from_le_bytes(fb[12..16].try_into()?),
            },
            0x09 => OpCode::ChoiceInit,
            0x0A => OpCode::ChoiceAdd {
                choice_val: fb[2],
                tblstr_off: u32::from_le_bytes(fb[4..8].try_into()?),
            },
            0x0B => OpCode::ChoiceShow {
                dst_var: i16::from_le_bytes(fb[2..4].try_into()?),
            },
            0x0C => {
                extra = fb[3] as usize;
                OpCode::ChangeScript {
                    name: read_str(extra)?,
                }
            }
            0x12 => {
                extra = fb[3] as usize;
                OpCode::PlayMovie {
                    name: read_str(extra)?,
                }
            }
            0x13 => {
                let b3 = fb[3];
                let voice = if b3 != 0xFF && b3 > 0 {
                    extra = b3 as usize;
                    Some(read_str(extra)?)
                } else {
                    None
                };
                OpCode::ShowText {
                    spk_off: i32::from_le_bytes(fb[4..8].try_into()?),
                    txt_idx: u32::from_le_bytes(fb[8..12].try_into()?),
                    voice,
                }
            }
            0x14 => OpCode::HideMsgWin,
            0x15 => {
                extra = fb[4] as usize;
                OpCode::LoadImage {
                    layer: fb[3] as i8,
                    name: read_str(extra)?,
                }
            }
            0x16 => OpCode::Transition {
                trans_type: fb[2] as i8,
                duration_ms: u32::from_le_bytes(fb[4..8].try_into()?),
            },
            0x17 => OpCode::ClearLayer { layer: fb[2] as i8 },
            0x19 => OpCode::FadeOutBlack {
                duration_ms: u32::from_le_bytes(fb[4..8].try_into()?),
            },
            0x1A => OpCode::FadeInBlack {
                duration_ms: u32::from_le_bytes(fb[4..8].try_into()?),
            },
            0x1D => OpCode::InstantBlack,
            0x1F => OpCode::FadeOutWhite {
                duration_ms: u32::from_le_bytes(fb[4..8].try_into()?),
            },
            0x20 => OpCode::FadeInWhite {
                duration_ms: u32::from_le_bytes(fb[4..8].try_into()?),
            },
            0x21 => OpCode::FlashWhite,
            0x22 => OpCode::ShakeScreen,
            0x23 => OpCode::SetSceneMode { mode: fb[2] as i8 },
            0x27 => OpCode::EndScript,
            0x29 => OpCode::DisableMsgUI,
            0x2A => OpCode::GotoTitle,
            0x3D => {
                extra = fb[3] as usize;
                OpCode::SetScriptTag {
                    tag: read_str(extra)?,
                }
            }
            0x3F => OpCode::RecoCheckExit,
            0x47 => OpCode::UnlockReco,
            0x4A => OpCode::RandVar {
                max_val: i32::from_le_bytes(fb[4..8].try_into()?),
                dst_var: i16::from_le_bytes(fb[8..10].try_into()?),
            },
            0x50 => {
                extra = fb[3] as usize;
                OpCode::PlayBGM {
                    fmt: fb[2],
                    loop_mode: fb[4],
                    name: read_str(extra)?,
                }
            }
            0x52 => {
                extra = fb[3] as usize;
                OpCode::PlaySE {
                    ch: fb[2],
                    name: read_str(extra)?,
                }
            }
            0x53 => OpCode::StopSE { ch: fb[3] },
            0x54 => OpCode::TuneSystemOp {
                cat: fb[2],
                sub: fb[3],
            },
            0x55 => OpCode::StopBGM,
            0x57 => OpCode::Wait {
                units: u32::from_le_bytes(fb[4..8].try_into()?),
            },
            0x58 => OpCode::LayerColorFilter {
                layer: fb[2] as i8,
                r: fb[3],
                g: fb[4],
                b: fb[5],
            },
            0x59 => OpCode::ScrollBG {
                dir: fb[2] as i8,
                x0: i16::from_le_bytes(fb[4..6].try_into()?),
                y0: i16::from_le_bytes(fb[6..8].try_into()?),
                dist: i16::from_le_bytes(fb[8..10].try_into()?),
                speed: i16::from_le_bytes(fb[10..12].try_into()?),
            },
            0x5A => OpCode::SetBGPos {
                x: i16::from_le_bytes(fb[2..4].try_into()?),
                y: i16::from_le_bytes(fb[4..6].try_into()?),
            },
            0x5C => OpCode::EndFlagOp {
                cmd: u16::from_le_bytes(fb[2..4].try_into()?),
            },
            0x5D => OpCode::StopVoice,
            0x5E => {
                extra = fb[2] as usize;
                OpCode::JumpLabelScr {
                    lbl_id: u32::from_le_bytes(fb[4..8].try_into()?),
                    scr_name: read_str(extra)?,
                }
            }
            0x5F => OpCode::FlashColor {
                r: fb[2],
                g: fb[3],
                b: fb[4],
            },
            0x60 => OpCode::FillBackColor {
                r: fb[2],
                g: fb[3],
                b: fb[4],
            },
            0x62 => {
                let len1 = fb[3] as usize;
                let len2 = fb[8] as usize;
                extra = len1 + len2;
                if str_base + extra > body.len() {
                    bail!("脚本 {name} 在 0x{pc:X} Op62 变长串越界");
                }
                let s1 = decode_xor_cp932(&body[str_base..str_base + len1]);
                let s2 = decode_xor_cp932(&body[str_base + len1..str_base + len1 + len2]);
                OpCode::LoadPartSprite {
                    slot: fb[2],
                    x: i16::from_le_bytes(fb[4..6].try_into()?),
                    y: i16::from_le_bytes(fb[6..8].try_into()?),
                    name: s1,
                    ext: s2,
                }
            }
            0x63 => OpCode::MovePartSprite {
                slot: fb[2],
                dur: i16::from_le_bytes(fb[4..6].try_into()?),
                tx: i16::from_le_bytes(fb[6..8].try_into()?),
                ty: i16::from_le_bytes(fb[8..10].try_into()?),
            },
            0x64 => OpCode::WaitPartSprite,
            0x65 => OpCode::FreePartSprite { slot: fb[2] },
            0x66 => OpCode::FadePartSprite {
                slot: fb[2],
                dur: i16::from_le_bytes(fb[4..6].try_into()?),
            },
            0x68 => OpCode::LongShakeOn,
            0x69 => OpCode::LongShakeOff,
            0x6A => OpCode::SpriteShakeOn { layer: fb[2] },
            0x6B => OpCode::SpriteShakeOff { layer: fb[2] },
            0x6C => {
                extra = fb[3] as usize;
                let scr_name = if extra > 0 { Some(read_str(extra)?) } else { None };
                OpCode::MarkScrDone { scr_name }
            }
            0x6D => {
                extra = fb[3] as usize;
                OpCode::CheckScrDone {
                    scr_name: read_str(extra)?,
                }
            }
            unknown => {
                bail!("脚本 {name} 在 0x{pc:X} 发现未登记 OpCode 0x{unknown:02X} (flen={flen})")
            }
        };

        let idx = insts.len();
        pc_to_idx.insert(pc as u32, idx);
        insts.push(CompiledInst { pc: pc as u32, op });
        pc += flen + extra;
    }

    Ok(CompiledScript {
        name: name.to_string(),
        insts,
        pc_to_idx,
    })
}

/// `label.scr` 条目
#[derive(Debug, Clone)]
pub struct LabelEntry {
    pub id: usize,
    pub src_file: String,
    pub label_name: String,
    pub target_pc: u32,
}

/// 解析 `label.scr`
pub fn parse_label_scr(bytes: &[u8]) -> Result<Vec<LabelEntry>> {
    let mut p = 0usize;
    let mut labels = Vec::new();
    while p < bytes.len() {
        if p + 4 > bytes.len() {
            bail!("label.scr 截断于 0x{p:X}");
        }
        let l1 = u32::from_le_bytes(bytes[p..p + 4].try_into()?) as usize;
        p += 4;
        let (s1, _, _) = SHIFT_JIS.decode(&bytes[p..p + l1]);
        p += l1;
        let l2 = u32::from_le_bytes(bytes[p..p + 4].try_into()?) as usize;
        p += 4;
        let (s2, _, _) = SHIFT_JIS.decode(&bytes[p..p + l2]);
        p += l2;
        let off = u32::from_le_bytes(bytes[p..p + 4].try_into()?);
        p += 4;
        labels.push(LabelEntry {
            id: labels.len(),
            src_file: s1.into_owned(),
            label_name: s2.into_owned(),
            target_pc: off,
        });
    }
    Ok(labels)
}

/// 脚本仓库（全量解析 189 个脚本 + 45 条标签）
pub struct ScriptRepo {
    pub scripts: HashMap<String, CompiledScript>,
    pub labels: Vec<LabelEntry>,
}

impl ScriptRepo {
    pub fn load_from_pak(pak: &TnhPak) -> Result<Self> {
        let label_bytes = pak.read_bytes("scr/label.scr")?;
        let labels = parse_label_scr(label_bytes)?;

        let mut scripts = HashMap::with_capacity(192);
        for entry in pak.entries() {
            if !entry.key.starts_with("scr/") || entry.key == "scr/label.scr" {
                continue;
            }
            let raw_name = &entry.key[4..];
            let stem = raw_name.trim_end_matches(".scr");
            let compiled = parse_scr(stem, pak.slice(entry))
                .with_context(|| format!("解析脚本失败: {}", entry.key))?;
            scripts.insert(stem.to_ascii_lowercase(), compiled);
        }

        if scripts.len() != 189 {
            bail!("脚本总数不等于 189: {}", scripts.len());
        }
        Ok(Self { scripts, labels })
    }

    pub fn get(&self, name: &str) -> Result<&CompiledScript> {
        let stem = name.trim().trim_end_matches(".scr").to_ascii_lowercase();
        self.scripts
            .get(&stem)
            .ok_or_else(|| anyhow!("找不到脚本: {name}"))
    }

    pub fn get_label(&self, lbl_id: u32) -> Result<&LabelEntry> {
        self.labels
            .get(lbl_id as usize)
            .ok_or_else(|| anyhow!("label.scr 越界: lbl_id={lbl_id}"))
    }
}

// ============================================================================
// 双语文本库（31,613 条中/日 100% 对齐，支持即时热切）
// ============================================================================
#[derive(Debug, Clone, Deserialize)]
pub struct BilingualSub {
    pub flag: u32,
    pub jp: String,
    pub cn: String,
}

#[derive(Debug, Clone, Deserialize)]
struct BilingualEntry {
    #[allow(dead_code)]
    ari_idx: u32,
    subs: Vec<BilingualSub>,
}

#[derive(Debug, Clone, Deserialize)]
struct BilingualPackJson {
    entries: Vec<BilingualEntry>,
}

pub struct BilingualDb {
    entries: Vec<Vec<BilingualSub>>,
}

impl BilingualDb {
    pub fn load_from_pak(pak: &TnhPak) -> Result<Self> {
        let raw = pak.read_bytes("meta/bilingual_tblstr.json")?;
        let parsed: BilingualPackJson =
            serde_json::from_slice(raw).context("解析 meta/bilingual_tblstr.json 失败")?;
        let entries = parsed.entries.into_iter().map(|e| e.subs).collect();
        Ok(Self { entries })
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// 按 `Op13` 的 `txt_idx` (ARI 主索引) 查询正文 (`flag == 0`)
    pub fn get_body(&self, txt_idx: u32, lang: Language) -> String {
        let Some(subs) = self.entries.get(txt_idx as usize) else {
            return String::new();
        };
        let target = subs.iter().find(|s| s.flag == 0).or_else(|| subs.first());
        match target {
            Some(s) => match lang {
                Language::ZhCn => s.cn.clone(),
                Language::JaJp => s.jp.clone(),
            },
            None => String::new(),
        }
    }

    /// 按 `TBLSTR.ARC` 原始字节偏移查询人名 (`flag == 2`) 或分支选项 (`flag == 3`)
    pub fn get_by_offset(&self, arc_off: u32, lang: Language) -> String {
        let tables = GameTables::global();
        let Some(r) = tables.tblstr_off_map.get(&arc_off) else {
            return String::new();
        };
        let Some(subs) = self.entries.get(r.ari_idx as usize) else {
            return String::new();
        };
        let Some(s) = subs.get(r.sub_idx as usize) else {
            return String::new();
        };
        match lang {
            Language::ZhCn => s.cn.clone(),
            Language::JaJp => s.jp.clone(),
        }
    }
}
