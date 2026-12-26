//! 原子存档、`.bak` 兜底恢复与全局配置/解锁持久化 (`env.json` + 100 槽 + QSave + SelSave)
//!
//! 遵循架构红线：
//! 1. 所有写盘强制执行：写 `.tmp` -> `sync_all()` (`fsync`) -> 备份旧档为 `.bak` -> 原子 `rename`；
//! 2. 读盘时若主文件缺失或解析损坏，自动回退 `.bak` 兜底；
//! 3. 存档严禁存明文对白，仅存逻辑 ID (`txt_idx` / `spk_off` / `voice`)，确保中/日双语 100% 互通。

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::script::Language;
use crate::vm::{AudioState, DialogueLogical, PendingChoiceState, StageState};

pub const SAVE_SCHEMA_VERSION: u32 = 1;
pub const MAX_SAVE_SLOTS: usize = 100;
pub const TOTAL_CG_SLOTS: usize = 581;
pub const TOTAL_RECO_SLOTS: usize = 67;
pub const TOTAL_READ_FLAGS: usize = 19_623;

/// 系统设置（1:1 覆盖 PC 原版 Win32 DIALOG 102/103/132/135 全 3 大分类 + 语言热切）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemConfig {
    // 1. 显示与语言
    pub language: Language,
    // 2. 声音与特效（DIALOG 102）
    pub voice_master_on: bool,
    pub keep_voice_on_advance: bool,
    /// 6 组角色独立语音开关：[リディア, ヒルダ, エレノア, ノーラ, 他男, 他女]
    pub char_voice_enabled: [bool; 6],
    pub bgm_on: bool,
    pub se_on: bool,
    pub loop_se_on: bool,
    pub effect_fade_on: bool,
    pub effect_wipe_on: bool,
    pub skip_effect_on_key: bool,
    // 3. 消息控制（DIALOG 103）
    pub force_skip_unread: bool,
    pub keep_skip_after_choice: bool,
    pub voice_infinite_repeat: bool,
    pub auto_wait_voice: bool,
    /// Auto 等待速度 (0..=100，默认 50 -> ~1.5s)
    pub auto_speed: u8,
    /// 文字显示速度 (0..=100，100=瞬显，默认 75)
    pub text_speed: u8,
    // 4. 音量（DIALOG 135）
    pub master_volume: f32,
    pub bgm_volume: f32,
    pub se_volume: f32,
    pub voice_volume: f32,
    pub bgm_mute: bool,
    pub se_mute: bool,
    pub voice_mute: bool,
}

impl Default for SystemConfig {
    fn default() -> Self {
        Self {
            language: Language::ZhCn,
            voice_master_on: true,
            keep_voice_on_advance: false,
            char_voice_enabled: [true; 6],
            bgm_on: true,
            se_on: true,
            loop_se_on: true,
            effect_fade_on: true,
            effect_wipe_on: true,
            skip_effect_on_key: true,
            force_skip_unread: false,
            keep_skip_after_choice: false,
            voice_infinite_repeat: false,
            auto_wait_voice: true,
            auto_speed: 50,
            text_speed: 75,
            master_volume: 1.0,
            bgm_volume: 0.8,
            se_volume: 0.85,
            voice_volume: 1.0,
            bgm_mute: false,
            se_mute: false,
            voice_mute: false,
        }
    }
}

/// 全局持久化档案（配置 + 581 CG 解锁 + 67 H 回想解锁 + 6 结局位 + 19,623 已读表）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalEnv {
    pub schema_version: u32,
    pub config: SystemConfig,
    pub clear_all: bool,
    pub happy_endings: [bool; 3],
    pub bad_endings: [bool; 3],
    pub cg_unlocked: Vec<bool>,
    pub reco_unlocked: Vec<bool>,
    pub read_flags: Vec<bool>,
}

impl Default for GlobalEnv {
    fn default() -> Self {
        Self {
            schema_version: SAVE_SCHEMA_VERSION,
            config: SystemConfig::default(),
            clear_all: false,
            happy_endings: [false; 3],
            bad_endings: [false; 3],
            cg_unlocked: vec![false; TOTAL_CG_SLOTS],
            reco_unlocked: vec![false; TOTAL_RECO_SLOTS],
            read_flags: vec![false; TOTAL_READ_FLAGS],
        }
    }
}

impl GlobalEnv {
    pub fn normalize(&mut self) {
        self.schema_version = SAVE_SCHEMA_VERSION;
        self.cg_unlocked.resize(TOTAL_CG_SLOTS, false);
        self.reco_unlocked.resize(TOTAL_RECO_SLOTS, false);
        self.read_flags.resize(TOTAL_READ_FLAGS, false);
    }

    pub fn mark_read(&mut self, txt_idx: u32) -> bool {
        let i = txt_idx as usize;
        if i < self.read_flags.len() {
            let prev = self.read_flags[i];
            self.read_flags[i] = true;
            return !prev;
        }
        false
    }

    pub fn is_read(&self, txt_idx: u32) -> bool {
        self.read_flags.get(txt_idx as usize).copied().unwrap_or(false)
    }

    pub fn unlock_cg(&mut self, env_idx: usize) -> bool {
        if env_idx < self.cg_unlocked.len() && !self.cg_unlocked[env_idx] {
            self.cg_unlocked[env_idx] = true;
            return true;
        }
        false
    }

    pub fn unlock_reco(&mut self, reco_idx: usize) -> bool {
        if reco_idx < self.reco_unlocked.len() && !self.reco_unlocked[reco_idx] {
            self.reco_unlocked[reco_idx] = true;
            return true;
        }
        false
    }

    pub fn unlock_all_gallery(&mut self) {
        self.clear_all = true;
        self.happy_endings = [true; 3];
        self.bad_endings = [true; 3];
        self.cg_unlocked.fill(true);
        self.reco_unlocked.fill(true);
    }

    /// 导入原盘 `SAVE\env.ini`（5,032 B，魔数 `"PJM\0"`）中的 CG 与回想解锁记录
    pub fn import_original_env_ini(&mut self, bytes: &[u8]) -> Result<(usize, usize)> {
        if bytes.len() < 0x13A8 || &bytes[0..4] != b"PJM\0" {
            bail!("非法的原版 env.ini 文件（需 >= 5032B 且以 PJM\\0 开头）");
        }
        let mut cg_cnt = 0usize;
        for i in 0..TOTAL_CG_SLOTS {
            let off = 0x015C + i * 4;
            let v = u32::from_le_bytes(bytes[off..off + 4].try_into()?);
            if v != 0 {
                self.cg_unlocked[i] = true;
                cg_cnt += 1;
            }
        }
        let mut reco_cnt = 0usize;
        for i in 0..TOTAL_RECO_SLOTS {
            let off = 0x1258 + i * 4;
            let v = u32::from_le_bytes(bytes[off..off + 4].try_into()?);
            if v != 0 {
                self.reco_unlocked[i] = true;
                reco_cnt += 1;
            }
        }
        if cg_cnt > 0 || reco_cnt > 0 {
            self.clear_all = true;
        }
        Ok((cg_cnt, reco_cnt))
    }
}

/// 存档时若正处于调律 UI 阻塞态，显式记录以便读档精确还原
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedTuneWait {
    Heroine,
    Node { heroine_id: usize },
}

/// 单个存档快照（纯逻辑状态，跨语种 100% 互通）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveSnapshot {
    pub schema_version: u32,
    pub timestamp: String,
    pub script_name: String,
    pub pc: u32,
    pub scene_tag: String,
    pub scene_mode: i8,
    pub msg_ui_disabled: bool,
    pub is_recollection: bool,
    /// 摘要标题对应的逻辑文本索引（切语言自动按当前语言渲染）
    pub preview_txt_idx: Option<u32>,
    pub preview_spk_off: i32,
    pub vars: Vec<i32>,
    pub done_scripts: Vec<String>,
    pub stage: StageState,
    pub audio: AudioState,
    pub current_dialogue: Option<DialogueLogical>,
    pub backlog: Vec<DialogueLogical>,
    pub pending_choices: Option<PendingChoiceState>,
    /// 调律选人 / 3x12 调律盘等待态（向后兼容旧存档，缺省为 None）
    #[serde(default)]
    pub tune_wait_state: Option<SavedTuneWait>,
    /// 最近一次进入 `Op54(0,0)` 选人界面时的返回点 `(script_name, inst_idx)`
    #[serde(default)]
    pub last_tune_heroine_return: Option<(String, usize)>,
}

/// 存档槽摘要（用于 10 页 × 10 槽列表快速渲染）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveSlotSummary {
    pub slot: usize,
    pub exists: bool,
    pub timestamp: String,
    pub script_name: String,
    pub preview_txt_idx: Option<u32>,
    pub preview_spk_off: i32,
    pub thumb_path: Option<String>,
}

/// 原子写盘核心：写 `.tmp` -> `sync_all()` -> 备份旧档至 `.bak` -> `rename` 覆盖
pub fn atomic_write_bytes(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|s| s.to_str()).unwrap_or("dat")
    ));
    let bak_path = path.with_extension(format!(
        "{}.bak",
        path.extension().and_then(|s| s.to_str()).unwrap_or("dat")
    ));

    {
        let mut f = File::create(&tmp_path)
            .with_context(|| format!("创建临时文件失败: {}", tmp_path.display()))?;
        f.write_all(data)?;
        f.sync_all()?;
    }

    if path.exists() {
        // 先保留一份 .bak 兜底备份（Windows 上 rename 前需覆盖目标）
        let _ = fs::copy(path, &bak_path);
        if let Ok(bf) = File::open(&bak_path) {
            let _ = bf.sync_all();
        }
        // Windows std::fs::rename 在目标已存在时可能报 EEXIST，先原子替换或 remove 后 rename
        if fs::rename(&tmp_path, path).is_err() {
            let _ = fs::remove_file(path);
            fs::rename(&tmp_path, path)
                .with_context(|| format!("原子覆盖目标文件失败: {}", path.display()))?;
        }
    } else {
        fs::rename(&tmp_path, path)
            .with_context(|| format!("原子落盘失败: {}", path.display()))?;
    }
    Ok(())
}

pub fn atomic_write_json<T: Serialize>(path: &Path, val: &T) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(val)?;
    atomic_write_bytes(path, &bytes)
}

/// 带 `.bak` 自动兜底的 JSON 读取
pub fn read_json_with_bak<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let bak_path = path.with_extension(format!(
        "{}.bak",
        path.extension().and_then(|s| s.to_str()).unwrap_or("dat")
    ));
    if path.exists() {
        if let Ok(raw) = fs::read(path) {
            if let Ok(parsed) = serde_json::from_slice::<T>(&raw) {
                return Ok(Some(parsed));
            }
        }
    }
    if bak_path.exists() {
        let raw = fs::read(&bak_path)
            .with_context(|| format!("主档损坏且读取 .bak 失败: {}", bak_path.display()))?;
        let parsed = serde_json::from_slice::<T>(&raw)
            .with_context(|| format!(".bak 备份反序列化失败: {}", bak_path.display()))?;
        return Ok(Some(parsed));
    }
    Ok(None)
}

/// 存档目录管理器
pub struct SaveManager {
    root: PathBuf,
}

impl SaveManager {
    pub fn new<P: AsRef<Path>>(root: P) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    pub fn env_path(&self) -> PathBuf {
        self.root.join("env.json")
    }

    pub fn slot_path(&self, slot: usize) -> PathBuf {
        self.root.join(format!("save_{slot:03}.json"))
    }

    pub fn slot_thumb_path(&self, slot: usize) -> PathBuf {
        self.root.join(format!("save_{slot:03}.png"))
    }

    pub fn qsave_path(&self) -> PathBuf {
        self.root.join("qsave.json")
    }

    pub fn selsave_path(&self) -> PathBuf {
        self.root.join("selsave.json")
    }

    pub fn load_env(&self) -> Result<GlobalEnv> {
        let mut env = read_json_with_bak::<GlobalEnv>(&self.env_path())?.unwrap_or_default();
        env.normalize();
        Ok(env)
    }

    pub fn save_env(&self, env: &GlobalEnv) -> Result<()> {
        atomic_write_json(&self.env_path(), env)
    }

    pub fn save_slot(&self, slot: usize, snap: &SaveSnapshot, thumb_png: Option<&[u8]>) -> Result<()> {
        if slot == 0 || slot > MAX_SAVE_SLOTS {
            bail!("存档槽位越界 (需 1..={MAX_SAVE_SLOTS}): {slot}");
        }
        atomic_write_json(&self.slot_path(slot), snap)?;
        if let Some(png_bytes) = thumb_png {
            atomic_write_bytes(&self.slot_thumb_path(slot), png_bytes)?;
        }
        Ok(())
    }

    pub fn load_slot(&self, slot: usize) -> Result<Option<SaveSnapshot>> {
        if slot == 0 || slot > MAX_SAVE_SLOTS {
            bail!("存档槽位越界 (需 1..={MAX_SAVE_SLOTS}): {slot}");
        }
        read_json_with_bak(&self.slot_path(slot))
    }

    pub fn save_qsave(&self, snap: &SaveSnapshot) -> Result<()> {
        atomic_write_json(&self.qsave_path(), snap)
    }

    pub fn load_qsave(&self) -> Result<Option<SaveSnapshot>> {
        read_json_with_bak(&self.qsave_path())
    }

    pub fn save_selsave(&self, snap: &SaveSnapshot) -> Result<()> {
        atomic_write_json(&self.selsave_path(), snap)
    }

    pub fn load_selsave(&self) -> Result<Option<SaveSnapshot>> {
        read_json_with_bak(&self.selsave_path())
    }

    pub fn list_slot_summaries(&self, page: usize) -> Vec<SaveSlotSummary> {
        let start = page * 10 + 1;
        let end = (start + 9).min(MAX_SAVE_SLOTS);
        let mut out = Vec::with_capacity(10);
        for slot in start..=end {
            if let Ok(Some(snap)) = self.load_slot(slot) {
                let tp = self.slot_thumb_path(slot);
                out.push(SaveSlotSummary {
                    slot,
                    exists: true,
                    timestamp: snap.timestamp,
                    script_name: snap.script_name,
                    preview_txt_idx: snap.preview_txt_idx,
                    preview_spk_off: snap.preview_spk_off,
                    thumb_path: if tp.exists() {
                        Some(tp.to_string_lossy().into_owned())
                    } else {
                        None
                    },
                });
            } else {
                out.push(SaveSlotSummary {
                    slot,
                    exists: false,
                    timestamp: String::new(),
                    script_name: String::new(),
                    preview_txt_idx: None,
                    preview_spk_off: -1,
                    thumb_path: None,
                });
            }
        }
        out
    }
}
