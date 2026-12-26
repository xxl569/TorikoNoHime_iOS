//! 57 条实证 OpCode 穷尽虚拟机、预约-提交双缓冲舞台与 3×12 调律盘规则引擎
//!
//! 单向数据流（No Double State）：Rust VM 为游戏唯一状态源，仅在状态跳变时发出 Dirty Flags 与增量事件。

use std::collections::HashSet;

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};

use crate::assets::voice_char_group;
use crate::save::{GlobalEnv, SaveSnapshot, SavedTuneWait, SAVE_SCHEMA_VERSION};
use crate::script::{BilingualDb, Language, OpCode, ScriptRepo};
use crate::tables::{GameTables, TuneNode};

pub const VAR_COUNT: usize = 128;
pub const MAX_BACKLOG: usize = 200;

/// 部件精灵槽状态 (`Op62..66`，最多 3 槽 0..=2)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartSpriteSlot {
    pub slot: u8,
    pub name: String,
    pub ext: String,
    pub x: i16,
    pub y: i16,
    pub alpha: u8,
}

/// 竖向/水平长图卷动状态 (`Op59`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScrollRequest {
    pub dir: i8,
    pub x0: i16,
    pub y0: i16,
    pub dist: i16,
    pub speed: i16,
}

/// 转场提交参数 (`Op16`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransitionSpec {
    /// `4` = Alpha 淡入，`5` = 灰度遮罩 (`alpha = clamp(progress * 2.0 - mask, 0.0, 1.0)`)
    pub trans_type: i8,
    pub duration_ms: u32,
    pub mask_name: Option<String>,
}

/// 舞台完整图层状态（用于活跃态、预约后台缓冲与存档快照）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageState {
    pub back_color: [u8; 3],
    pub bg_name: Option<String>,
    pub cg_name: Option<String>,
    pub bg_offset: [i16; 2],
    /// 3 槽立绘：`[0]=中槽(layer 2), [1]=左槽(layer 3), [2]=右槽(layer 4)`
    /// 互斥规则：中槽与左右严格互斥，左与右可并存
    pub sp_slots: [Option<String>; 3],
    /// 待用的遮罩图名 (`Op15 layer=8`)
    pub mask_name: Option<String>,
    /// 乘法色调滤镜 (`Op58`): `[BG, CenterSP, LeftSP, RightSP, CG]`
    pub color_filter_bg: Option<[u8; 3]>,
    pub color_filter_sp: [Option<[u8; 3]>; 3],
    pub color_filter_cg: Option<[u8; 3]>,
    /// 独立部件精灵槽 (0..=2)
    pub part_sprites: [Option<PartSpriteSlot>; 3],
    /// 持续屏幕震动 / 立绘抖动（测试指令 `Op68..6B`）
    pub long_shake: bool,
    pub sp_shake: [bool; 3],
    /// 菜单弹出时是否启用 `CGW` 白雾防露点遮罩
    pub cgw_shield_active: bool,
}

impl Default for StageState {
    fn default() -> Self {
        Self {
            back_color: [0, 0, 0],
            bg_name: None,
            cg_name: None,
            bg_offset: [0, 0],
            sp_slots: [None, None, None],
            mask_name: None,
            color_filter_bg: None,
            color_filter_sp: [None, None, None],
            color_filter_cg: None,
            part_sprites: [None, None, None],
            long_shake: false,
            sp_shake: [false; 3],
            cgw_shield_active: false,
        }
    }
}

/// 音频状态快照
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioState {
    pub bgm_name: Option<String>,
    pub bgm_loop: bool,
    pub loop_se_name: Option<String>,
    pub current_voice: Option<String>,
}

/// 纯逻辑对白记录（不含任何明文，100% 跨语种互通）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialogueLogical {
    pub spk_off: i32,
    pub txt_idx: u32,
    pub voice: Option<String>,
}

/// 渲染给表现层的已解码对白（随语言热切实时重新生成）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogueView {
    pub speaker: String,
    pub body: String,
    pub txt_idx: u32,
    pub voice: Option<String>,
    pub voice_playable: bool,
    pub is_read: bool,
}

/// 选项逻辑项
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChoiceItemLogical {
    pub choice_val: u8,
    pub tblstr_off: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingChoiceState {
    pub dst_var: i16,
    pub items: Vec<ChoiceItemLogical>,
}

/// 渲染给表现层的分支选项项
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChoiceView {
    pub choice_val: u8,
    pub label: String,
}

/// 调律盘单个节点实时状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TuneNodeStatus {
    Locked,
    Available,
    Completed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TuneNodeView {
    pub idx: usize,
    pub row: usize,
    pub col: usize,
    pub aps: String,
    pub x: i32,
    pub y: i32,
    pub req_level: i32,
    pub scr: String,
    pub status: TuneNodeStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TuneBoardView {
    pub heroine_id: usize,
    pub name_jp: String,
    pub name_cn: String,
    pub bg_parts: String,
    pub current_level: i32,
    pub remaining_points: i32,
    pub completed_count: usize,
    pub nodes: Vec<TuneNodeView>,
}

/// 单次瞬时演出/音频事件（由 Godot 表现层逐帧消费并清空）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum VmEvent {
    PlayBgm { name: String, looping: bool },
    StopBgm,
    PlaySe { ch: u8, name: String, looping: bool },
    StopSe { ch: u8 },
    PlayVoice { name: String },
    StopVoice,
    Transition(TransitionSpec),
    FadeOutBlack { duration_ms: u32 },
    FadeInBlack { duration_ms: u32 },
    FadeOutWhite { duration_ms: u32 },
    FadeInWhite { duration_ms: u32 },
    InstantBlack,
    FlashColor { r: u8, g: u8, b: u8 },
    ShakeScreen,
    ScrollBg(ScrollRequest),
    PlayMovie { name: String },
    HideMsgWin,
    DisableMsgUi,
    AutoSelSave,
    PartSpriteMove { slot: u8, dur: i16, tx: i16, ty: i16 },
    PartSpriteFade { slot: u8, dur: i16 },
}

/// VM 阻塞/推进状态
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum VmWaitState {
    Running,
    WaitingDialogue,
    WaitingChoice,
    WaitingTimer { duration_ms: u32 },
    WaitingTransition { duration_ms: u32 },
    WaitingScroll(ScrollRequest),
    WaitingMovie { name: String },
    WaitingPartSprite,
    WaitingTuneHeroine,
    WaitingTuneNode { heroine_id: usize },
    AtTitle,
    RecoEnded,
    ScriptEnded,
}

/// 增量脏标记
#[derive(Debug, Clone, Default)]
pub struct DirtyFlags {
    pub stage: bool,
    pub dialogue: bool,
    pub choices: bool,
    pub tune: bool,
    pub env_changed: bool,
}

/// 核心虚拟机
pub struct TorikoVm {
    pub script_name: String,
    pub inst_idx: usize,
    pub vars: [i32; VAR_COUNT],
    pub done_scripts: HashSet<String>,
    pub scene_tag: String,
    pub scene_mode: i8,
    pub msg_ui_disabled: bool,
    pub is_recollection: bool,

    /// 活跃舞台与后台预约缓冲 (`Op15` 写 `pending_stage`，`Op16` 提交到 `active_stage`)
    pub active_stage: StageState,
    pub pending_stage: StageState,
    pub audio: AudioState,
    pub current_dialogue: Option<DialogueLogical>,
    pub backlog: Vec<DialogueLogical>,

    choice_builder: Vec<ChoiceItemLogical>,
    pub pending_choices: Option<PendingChoiceState>,
    pub wait_state: VmWaitState,
    pub events: Vec<VmEvent>,
    pub dirty: DirtyFlags,

    /// 最近一次进入 `Op54(0,0)` 选人界面的返回点（用于死锁/旧档脱困返回选人）
    pub last_tune_heroine_return: Option<(String, usize)>,

    /// 确定性简易 PRNG（供 `Op4A RandVar` 使用）
    rng_state: u64,
}

impl Default for TorikoVm {
    fn default() -> Self {
        Self::new()
    }
}

impl TorikoVm {
    pub fn new() -> Self {
        Self {
            script_name: String::new(),
            inst_idx: 0,
            vars: [0; VAR_COUNT],
            done_scripts: HashSet::new(),
            scene_tag: String::new(),
            scene_mode: 0,
            msg_ui_disabled: false,
            is_recollection: false,
            active_stage: StageState::default(),
            pending_stage: StageState::default(),
            audio: AudioState::default(),
            current_dialogue: None,
            backlog: Vec::new(),
            choice_builder: Vec::new(),
            pending_choices: None,
            wait_state: VmWaitState::AtTitle,
            events: Vec::new(),
            dirty: DirtyFlags::default(),
            last_tune_heroine_return: None,
            rng_state: 0x2007_0613_548A_2811,
        }
    }

    pub fn set_rng_seed(&mut self, seed: u64) {
        self.rng_state = if seed == 0 { 1 } else { seed };
    }

    fn next_rand(&mut self, max_val: i32) -> i32 {
        if max_val <= 0 {
            return 0;
        }
        // Xorshift64*
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        let r = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        (r % (max_val as u64)) as i32
    }

    /// 重置并从头开始新游戏（加载 `init.scr`）
    pub fn start_new_game(&mut self, repo: &ScriptRepo) -> Result<()> {
        *self = Self::new();
        self.load_script(repo, "init", 0)?;
        Ok(())
    }

    /// 从品牌 Logo 演出开始（加载 `logo.scr`）
    pub fn start_from_logo(&mut self, repo: &ScriptRepo) -> Result<()> {
        *self = Self::new();
        self.load_script(repo, "logo", 0)?;
        Ok(())
    }

    /// 进入 H 场景回想模式
    pub fn start_recollection(&mut self, repo: &ScriptRepo, scr_name: &str) -> Result<()> {
        *self = Self::new();
        self.is_recollection = true;
        self.load_script(repo, scr_name, 0)?;
        Ok(())
    }

    /// 加载指定脚本及精确字节偏移 PC（支持本地直跳断点 `--script` / `--block`）
    pub fn load_script(&mut self, repo: &ScriptRepo, name: &str, target_pc: u32) -> Result<()> {
        let scr = repo.get(name)?;
        let idx = if target_pc == 0 {
            0
        } else {
            scr.find_pc(target_pc)?
        };
        self.script_name = scr.name.clone();
        self.inst_idx = idx;
        self.wait_state = VmWaitState::Running;
        Ok(())
    }

    /// 切换菜单 `CGW` 白雾防露点遮罩状态（进存读档/调律/菜单设为 true，退出设为 false）
    pub fn set_cgw_shield(&mut self, enabled: bool) {
        if self.active_stage.cgw_shield_active != enabled {
            self.active_stage.cgw_shield_active = enabled;
            self.pending_stage.cgw_shield_active = enabled;
            if self.active_stage.cg_name.is_some() {
                self.dirty.stage = true;
            }
        }
    }

    /// 导出可持久化的纯逻辑存档快照
    pub fn create_snapshot(&self, repo: &ScriptRepo, timestamp: String) -> SaveSnapshot {
        let pc = repo
            .get(&self.script_name)
            .ok()
            .and_then(|s| s.insts.get(self.inst_idx).map(|i| i.pc))
            .unwrap_or(0);
        let (preview_txt_idx, preview_spk_off) = match &self.current_dialogue {
            Some(d) => (Some(d.txt_idx), d.spk_off),
            None => match self.backlog.last() {
                Some(d) => (Some(d.txt_idx), d.spk_off),
                None => (None, -1),
            },
        };
        let mut done: Vec<String> = self.done_scripts.iter().cloned().collect();
        done.sort();
        let tune_wait_state = match self.wait_state {
            VmWaitState::WaitingTuneHeroine => Some(SavedTuneWait::Heroine),
            VmWaitState::WaitingTuneNode { heroine_id } => {
                Some(SavedTuneWait::Node { heroine_id })
            }
            _ => None,
        };
        SaveSnapshot {
            schema_version: SAVE_SCHEMA_VERSION,
            timestamp,
            script_name: self.script_name.clone(),
            pc,
            scene_tag: self.scene_tag.clone(),
            scene_mode: self.scene_mode,
            msg_ui_disabled: self.msg_ui_disabled,
            is_recollection: self.is_recollection,
            preview_txt_idx,
            preview_spk_off,
            vars: self.vars.to_vec(),
            done_scripts: done,
            stage: self.active_stage.clone(),
            audio: self.audio.clone(),
            current_dialogue: self.current_dialogue.clone(),
            backlog: self.backlog.clone(),
            pending_choices: self.pending_choices.clone(),
            tune_wait_state,
            last_tune_heroine_return: self.last_tune_heroine_return.clone(),
        }
    }

    /// 从快照精确恢复 VM 与舞台、音频、履历状态（跨语种 100% 互通）
    pub fn restore_snapshot(&mut self, repo: &ScriptRepo, snap: &SaveSnapshot) -> Result<()> {
        let scr = repo.get(&snap.script_name)?;
        let idx = if snap.pc == 0 {
            0
        } else {
            scr.find_pc(snap.pc)?
        };
        self.script_name = scr.name.clone();
        self.inst_idx = idx;
        self.vars = [0; VAR_COUNT];
        for (i, &v) in snap.vars.iter().take(VAR_COUNT).enumerate() {
            self.vars[i] = v;
        }
        self.done_scripts = snap.done_scripts.iter().cloned().collect();
        self.scene_tag = snap.scene_tag.clone();
        self.scene_mode = snap.scene_mode;
        self.msg_ui_disabled = snap.msg_ui_disabled;
        self.is_recollection = snap.is_recollection;
        self.active_stage = snap.stage.clone();
        self.active_stage.cgw_shield_active = false;
        self.pending_stage = self.active_stage.clone();
        self.audio = snap.audio.clone();
        self.current_dialogue = snap.current_dialogue.clone();
        self.backlog = snap.backlog.clone();
        self.pending_choices = snap.pending_choices.clone();
        self.last_tune_heroine_return = snap.last_tune_heroine_return.clone();
        self.choice_builder.clear();
        self.events.clear();

        // 恢复音频播放事件
        if let Some(ref bgm) = self.audio.bgm_name {
            self.events.push(VmEvent::PlayBgm {
                name: bgm.clone(),
                looping: self.audio.bgm_loop,
            });
        } else {
            self.events.push(VmEvent::StopBgm);
        }
        if let Some(ref se) = self.audio.loop_se_name {
            self.events.push(VmEvent::PlaySe {
                ch: 0,
                name: se.clone(),
                looping: true,
            });
        } else {
            self.events.push(VmEvent::StopSe { ch: 0 });
        }
        self.events.push(VmEvent::StopVoice);

        self.wait_state = if let Some(ref tw) = snap.tune_wait_state {
            self.dirty.tune = true;
            match tw {
                SavedTuneWait::Heroine => VmWaitState::WaitingTuneHeroine,
                SavedTuneWait::Node { heroine_id } => VmWaitState::WaitingTuneNode {
                    heroine_id: (*heroine_id).min(2),
                },
            }
        } else if self.pending_choices.is_some() {
            VmWaitState::WaitingChoice
        } else if self.current_dialogue.is_some() {
            VmWaitState::WaitingDialogue
        } else {
            VmWaitState::Running
        };

        self.dirty.stage = true;
        self.dirty.dialogue = true;
        self.dirty.choices = true;
        Ok(())
    }

    /// 渲染当前对白（按当前语言即时生成，热切语言瞬间生效）
    pub fn current_dialogue_view(&self, db: &BilingualDb, env: &GlobalEnv) -> Option<DialogueView> {
        let d = self.current_dialogue.as_ref()?;
        Some(render_dialogue(d, db, env))
    }

    /// 渲染履历列表（按当前语言即时重排）
    pub fn backlog_views(&self, db: &BilingualDb, env: &GlobalEnv) -> Vec<DialogueView> {
        self.backlog
            .iter()
            .map(|d| render_dialogue(d, db, env))
            .collect()
    }

    /// 渲染当前分支选项列表（按当前语言即时重排）
    pub fn current_choice_views(&self, db: &BilingualDb, lang: Language) -> Vec<ChoiceView> {
        let Some(ref pc) = self.pending_choices else {
            return Vec::new();
        };
        pc.items
            .iter()
            .map(|it| ChoiceView {
                choice_val: it.choice_val,
                label: db.get_by_offset(it.tblstr_off, lang),
            })
            .collect()
    }

    /// 计算 3×12 调律盘实时解锁状态（完全复刻 `0x413A20..0x413B55`）
    pub fn get_tune_board(&self, heroine_id: usize) -> Result<TuneBoardView> {
        let tables = GameTables::global();
        let h = tables
            .raw
            .tune_heroines
            .get(heroine_id)
            .ok_or_else(|| anyhow!("调律盘女主索引越界: {heroine_id}"))?;
        let current_level = self.vars[12 + heroine_id];
        let remaining_points = self.vars[18];

        let mut completed_count = 0usize;
        let mut nodes = Vec::with_capacity(12);
        for node in &h.nodes {
            let status = self.eval_tune_node_status(h.nodes.as_slice(), node, current_level);
            if status == TuneNodeStatus::Completed {
                completed_count += 1;
            }
            nodes.push(TuneNodeView {
                idx: node.idx,
                row: node.row,
                col: node.col,
                aps: node.aps.clone(),
                x: node.x,
                y: node.y,
                req_level: node.req_level,
                scr: node.scr.clone(),
                status,
            });
        }

        Ok(TuneBoardView {
            heroine_id,
            name_jp: h.name_jp.clone(),
            name_cn: h.name_cn.clone(),
            bg_parts: h.bg_parts.clone(),
            current_level,
            remaining_points,
            completed_count,
            nodes,
        })
    }

    fn is_scr_done(&self, scr_name: &str) -> bool {
        let key = scr_name.trim().trim_end_matches(".scr").to_ascii_lowercase();
        self.done_scripts.contains(&key)
    }

    fn eval_tune_node_status(
        &self,
        all_nodes: &[TuneNode],
        node: &TuneNode,
        current_level: i32,
    ) -> TuneNodeStatus {
        if self.is_scr_done(&node.scr) {
            return TuneNodeStatus::Completed;
        }
        if current_level < node.req_level {
            return TuneNodeStatus::Locked;
        }
        // 纵横树形前置依赖：
        // a1(0) 无前置；每行首列 b1(3)/c1(6)/d1(9) 须先完成上一行首列 idx-3；
        // 第 2/3 列 (*2/*3) 须先完成同排左侧 idx-1。
        let prereq_ok = if node.idx == 0 {
            true
        } else if node.col == 0 {
            self.is_scr_done(&all_nodes[node.idx - 3].scr)
        } else {
            self.is_scr_done(&all_nodes[node.idx - 1].scr)
        };

        if prereq_ok {
            TuneNodeStatus::Available
        } else {
            TuneNodeStatus::Locked
        }
    }

    /// 精确复刻 `0x4129F0 (CountTuneDone)`
    pub fn count_tune_done(&self, heroine_filter: i32, req_level_filter: i32) -> i32 {
        let tables = GameTables::global();
        if heroine_filter >= 3 {
            return 0;
        }
        let range = if heroine_filter < 0 {
            0..3
        } else {
            (heroine_filter as usize)..(heroine_filter as usize + 1)
        };
        let mut count = 0i32;
        for h_idx in range {
            for node in &tables.raw.tune_heroines[h_idx].nodes {
                if !self.is_scr_done(&node.scr) {
                    continue;
                }
                if req_level_filter >= 0 && node.req_level != req_level_filter {
                    continue;
                }
                count += 1;
            }
        }
        count
    }

    /// 玩家点击推进（确认当前对白 / 跳过等待或动画）
    pub fn advance(&mut self) {
        match self.wait_state {
            VmWaitState::WaitingDialogue
            | VmWaitState::WaitingTimer { .. }
            | VmWaitState::WaitingTransition { .. }
            | VmWaitState::WaitingScroll(_)
            | VmWaitState::WaitingMovie { .. }
            | VmWaitState::WaitingPartSprite => {
                self.wait_state = VmWaitState::Running;
            }
            _ => {}
        }
    }

    /// 玩家选择分支选项 (`Op0B`)
    pub fn select_choice(&mut self, choice_val: u8) -> Result<()> {
        if self.wait_state != VmWaitState::WaitingChoice {
            bail!("当前不处于分支选择等待状态: {:?}", self.wait_state);
        }
        let pc = self
            .pending_choices
            .take()
            .ok_or_else(|| anyhow!("pending_choices 为空"))?;
        if !pc.items.iter().any(|i| i.choice_val == choice_val) {
            self.pending_choices = Some(pc);
            bail!("非法的分支选项值: {choice_val}");
        }
        let v_idx = pc.dst_var as usize;
        if v_idx < VAR_COUNT {
            self.vars[v_idx] = choice_val as i32;
        }
        self.dirty.choices = true;
        self.wait_state = VmWaitState::Running;
        Ok(())
    }

    /// 统计某女主当前处于 `Available`（可执行）状态的调教节点数量
    /// 精确对齐 `GAME_SYS.EXE (0x4125C6..0x4125D7 / 0x413300..0x413315)` OP 禁重选及全满防死锁规则
    pub fn count_tune_available(&self, heroine_id: usize) -> usize {
        self.get_tune_board(heroine_id)
            .map(|b| {
                b.nodes
                    .iter()
                    .filter(|n| n.status == TuneNodeStatus::Available)
                    .count()
            })
            .unwrap_or(0)
    }

    /// 玩家在 `Op54(0,0)` 选择调律女主 (`0=リディア / 1=ヒルダ / 2=エレノア`)
    pub fn select_tune_heroine(&mut self, heroine_id: usize) -> Result<()> {
        if self.wait_state != VmWaitState::WaitingTuneHeroine {
            bail!("当前不处于选人界面状态");
        }
        if heroine_id >= 3 {
            bail!("女主索引越界: {heroine_id}");
        }
        // 严禁进入当前阶段已无可执行调教节点的女主（如 OP 阶段已完成 Chapter 0 或后期 12/12 全满），防调律盘死锁
        if self.count_tune_available(heroine_id) == 0 {
            let any_avail = (0..3).any(|h| self.count_tune_available(h) > 0);
            if any_avail {
                bail!("女主 {heroine_id} 当前阶段已无可选调律节点，请选择其他角色");
            }
        }
        self.vars[15] = heroine_id as i32;
        self.dirty.tune = true;
        self.wait_state = VmWaitState::Running;
        Ok(())
    }

    /// 玩家在 `Op54(0,1)` 确认执行某调教节点 (`0..12`)
    pub fn select_tune_node(&mut self, repo: &ScriptRepo, node_idx: usize) -> Result<()> {
        let heroine_id = match self.wait_state {
            VmWaitState::WaitingTuneNode { heroine_id } => heroine_id,
            _ => bail!("当前不处于调教指令盘界面状态"),
        };
        let board = self.get_tune_board(heroine_id)?;
        let node = board
            .nodes
            .get(node_idx)
            .ok_or_else(|| anyhow!("调教节点越界: {node_idx}"))?;
        if node.status != TuneNodeStatus::Available {
            bail!("调教节点 {node_idx} ({}) 当前不可选: {:?}", node.scr, node.status);
        }
        // 精确复刻 GAME_SYS.EXE (0x4130F3..0x413109): 扣减后下限钳制为 0
        self.vars[18] = (self.vars[18] - 1).max(0);
        self.vars[19] = node_idx as i32;
        self.dirty.tune = true;
        self.load_script(repo, &node.scr, 0)?;
        Ok(())
    }

    /// 应急/脱困返回 `Op54(0,0)` 三女主选人界面（兼容卡在 0 可选节点调律盘的旧存档）
    pub fn return_to_tune_heroine(&mut self, repo: &ScriptRepo) -> Result<()> {
        if !matches!(self.wait_state, VmWaitState::WaitingTuneNode { .. }) {
            bail!("当前不处于调教指令盘界面状态");
        }
        if let Some((ref scr_name, inst_idx)) = self.last_tune_heroine_return {
            if let Ok(scr) = repo.get(scr_name) {
                if inst_idx <= scr.insts.len() {
                    self.script_name = scr.name.clone();
                    self.inst_idx = inst_idx;
                    self.wait_state = VmWaitState::WaitingTuneHeroine;
                    self.dirty.tune = true;
                    return Ok(());
                }
            }
        }
        // 旧存档无 last_tune_heroine_return 时的智能重构：定位到当前章节的 Op54(0,0) 后一条指令
        let fallback_scr = if self.vars[11] == 0 {
            let op_done = self.count_tune_done(-1, 0);
            match op_done {
                0 => "05_共通_ＯＰキャラ選択前_01",
                1 => "05_共通_ＯＰキャラ選択前_02",
                _ => "05_共通_ＯＰキャラ選択前_03",
            }
        } else if self.vars[11] == 1 {
            "daycheck02_01"
        } else if self.vars[11] == 2 {
            "daycheck03_01"
        } else {
            "daycheck04_01"
        };
        let scr = repo.get(fallback_scr)?;
        let resume_idx = scr
            .insts
            .iter()
            .position(|ci| matches!(ci.op, OpCode::TuneSystemOp { cat: 0, sub: 0 }))
            .map(|i| i + 1)
            .ok_or_else(|| anyhow!("兜底脚本 {fallback_scr} 未找到 Op54(0,0)"))?;
        self.script_name = scr.name.clone();
        self.inst_idx = resume_idx;
        self.last_tune_heroine_return = Some((scr.name.clone(), resume_idx));
        self.wait_state = VmWaitState::WaitingTuneHeroine;
        self.dirty.tune = true;
        Ok(())
    }

    /// 驱动 VM 执行直到遇到下一个阻塞点（对白、分支、等待、转场、视频、调律、标题、结束）
    pub fn step_until_wait(
        &mut self,
        repo: &ScriptRepo,
        env: &mut GlobalEnv,
        fast_skip: bool,
    ) -> Result<VmWaitState> {
        let mut safety_steps = 0usize;
        while self.wait_state == VmWaitState::Running {
            safety_steps += 1;
            if safety_steps > 200_000 {
                bail!(
                    "VM 单步循环超过安全上限 (script={}, inst_idx={})",
                    self.script_name,
                    self.inst_idx
                );
            }
            let inst = {
                let scr = repo.get(&self.script_name)?;
                match scr.insts.get(self.inst_idx) {
                    Some(i) => i.clone(),
                    None => {
                        self.wait_state = VmWaitState::ScriptEnded;
                        break;
                    }
                }
            };
            self.inst_idx += 1;
            self.exec_opcode(repo, env, &inst.op, fast_skip)?;
        }
        Ok(self.wait_state.clone())
    }

    fn eval_operand(&self, val: i32, is_imm: bool) -> i32 {
        if is_imm {
            val
        } else {
            let idx = val as usize;
            if idx < VAR_COUNT {
                self.vars[idx]
            } else {
                0
            }
        }
    }

    fn exec_opcode(
        &mut self,
        repo: &ScriptRepo,
        env: &mut GlobalEnv,
        op: &OpCode,
        fast_skip: bool,
    ) -> Result<()> {
        match op {
            OpCode::SetVar { var_id, val } => {
                if (*var_id as usize) < VAR_COUNT {
                    self.vars[*var_id as usize] = *val;
                }
            }
            OpCode::AddVar { var_id, delta } => {
                if (*var_id as usize) < VAR_COUNT {
                    self.vars[*var_id as usize] = self.vars[*var_id as usize].wrapping_add(*delta);
                }
            }
            OpCode::Jump { target_pc } => {
                let scr = repo.get(&self.script_name)?;
                self.inst_idx = scr.find_pc(*target_pc)?;
            }
            OpCode::JumpIfEq {
                mode,
                a,
                b,
                target_pc,
            } => {
                let va = self.eval_operand(*a, (mode & 1) != 0);
                let vb = self.eval_operand(*b, (mode & 2) != 0);
                if va == vb {
                    let scr = repo.get(&self.script_name)?;
                    self.inst_idx = scr.find_pc(*target_pc)?;
                }
            }
            OpCode::JumpIfNe {
                mode,
                a,
                b,
                target_pc,
            } => {
                let va = self.eval_operand(*a, (mode & 1) != 0);
                let vb = self.eval_operand(*b, (mode & 2) != 0);
                if va != vb {
                    let scr = repo.get(&self.script_name)?;
                    self.inst_idx = scr.find_pc(*target_pc)?;
                }
            }
            OpCode::JumpIfGt {
                mode,
                a,
                b,
                target_pc,
            } => {
                let va = self.eval_operand(*a, (mode & 1) != 0);
                let vb = self.eval_operand(*b, (mode & 2) != 0);
                if va > vb {
                    let scr = repo.get(&self.script_name)?;
                    self.inst_idx = scr.find_pc(*target_pc)?;
                }
            }
            OpCode::JumpIfLt {
                mode,
                a,
                b,
                target_pc,
            } => {
                let va = self.eval_operand(*a, (mode & 1) != 0);
                let vb = self.eval_operand(*b, (mode & 2) != 0);
                if va < vb {
                    let scr = repo.get(&self.script_name)?;
                    self.inst_idx = scr.find_pc(*target_pc)?;
                }
            }
            OpCode::ChoiceInit => {
                self.choice_builder.clear();
                self.pending_choices = None;
                // 原版 `0x09` 自动触发 `SELSAVE.DAT` 供「返回上一选项」
                self.events.push(VmEvent::AutoSelSave);
            }
            OpCode::ChoiceAdd {
                choice_val,
                tblstr_off,
            } => {
                self.choice_builder.push(ChoiceItemLogical {
                    choice_val: *choice_val,
                    tblstr_off: *tblstr_off,
                });
            }
            OpCode::ChoiceShow { dst_var } => {
                let items = std::mem::take(&mut self.choice_builder);
                self.pending_choices = Some(PendingChoiceState {
                    dst_var: *dst_var,
                    items,
                });
                self.dirty.choices = true;
                self.wait_state = VmWaitState::WaitingChoice;
            }
            OpCode::ChangeScript { name } => {
                if !self.is_recollection {
                    self.scene_mode = 2;
                }
                self.load_script(repo, name, 0)?;
            }
            OpCode::PlayMovie { name } => {
                self.events.push(VmEvent::PlayMovie { name: name.clone() });
                if !fast_skip {
                    self.wait_state = VmWaitState::WaitingMovie { name: name.clone() };
                }
            }
            OpCode::ShowText {
                spk_off,
                txt_idx,
                voice,
            } => {
                self.msg_ui_disabled = false;
                if env.mark_read(*txt_idx) {
                    self.dirty.env_changed = true;
                }
                let entry = DialogueLogical {
                    spk_off: *spk_off,
                    txt_idx: *txt_idx,
                    voice: voice.clone(),
                };
                self.current_dialogue = Some(entry.clone());
                self.backlog.push(entry);
                if self.backlog.len() > MAX_BACKLOG {
                    let overflow = self.backlog.len() - MAX_BACKLOG;
                    self.backlog.drain(0..overflow);
                }

                // 无语音句必须清空当前语音槽，严禁重播上一句语音
                match voice {
                    Some(v) => {
                        self.audio.current_voice = Some(v.clone());
                        let grp = voice_char_group(v);
                        if env.config.voice_master_on
                            && !env.config.voice_mute
                            && env.config.char_voice_enabled[grp]
                        {
                            self.events.push(VmEvent::PlayVoice { name: v.clone() });
                        } else if !env.config.keep_voice_on_advance {
                            self.events.push(VmEvent::StopVoice);
                        }
                    }
                    None => {
                        self.audio.current_voice = None;
                        if !env.config.keep_voice_on_advance {
                            self.events.push(VmEvent::StopVoice);
                        }
                    }
                }
                self.dirty.dialogue = true;
                self.wait_state = VmWaitState::WaitingDialogue;
            }
            OpCode::HideMsgWin => {
                self.current_dialogue = None;
                self.dirty.dialogue = true;
                self.events.push(VmEvent::HideMsgWin);
            }
            OpCode::LoadImage { layer, name } => {
                match *layer {
                    0 => {
                        // 换 BG：自动清全立绘 + 清 CG/滤镜 + 重置卷动
                        self.pending_stage.bg_name = Some(name.clone());
                        self.pending_stage.cg_name = None;
                        self.pending_stage.sp_slots = [None, None, None];
                        self.pending_stage.bg_offset = [0, 0];
                        self.pending_stage.color_filter_cg = None;
                        self.pending_stage.color_filter_sp = [None, None, None];
                    }
                    2 => {
                        // 中立绘：与左右互斥
                        self.pending_stage.sp_slots[0] = Some(name.clone());
                        self.pending_stage.sp_slots[1] = None;
                        self.pending_stage.sp_slots[2] = None;
                    }
                    3 => {
                        // 左立绘：清中槽，右槽保留
                        self.pending_stage.sp_slots[0] = None;
                        self.pending_stage.sp_slots[1] = Some(name.clone());
                    }
                    4 => {
                        // 右立绘：清中槽，左槽保留
                        self.pending_stage.sp_slots[0] = None;
                        self.pending_stage.sp_slots[2] = Some(name.clone());
                    }
                    7 => {
                        // 换 CG：自动清全立绘 + 清 BG/滤镜 + 重置卷动 + 解锁 CG 鉴赏
                        self.pending_stage.cg_name = Some(name.clone());
                        self.pending_stage.bg_name = None;
                        self.pending_stage.sp_slots = [None, None, None];
                        self.pending_stage.bg_offset = [0, 0];
                        self.pending_stage.color_filter_bg = None;
                        self.pending_stage.color_filter_sp = [None, None, None];
                        if let Some(env_idx) = GameTables::global().find_cg_env_idx(name) {
                            if env.unlock_cg(env_idx) {
                                self.dirty.env_changed = true;
                            }
                        }
                    }
                    8 => {
                        // 灰度遮罩图
                        self.pending_stage.mask_name = Some(name.clone());
                    }
                    _ => {}
                }
            }
            OpCode::Transition {
                trans_type,
                duration_ms,
            } => {
                let dur = if *duration_ms == 0 { 500 } else { *duration_ms };
                let mask_name = if *trans_type == 5 {
                    self.pending_stage.mask_name.clone()
                } else {
                    None
                };
                // 提交后台缓冲至活跃舞台
                self.active_stage = self.pending_stage.clone();
                self.dirty.stage = true;

                let skip_fx = fast_skip
                    || (*trans_type == 4 && !env.config.effect_fade_on)
                    || (*trans_type == 5 && !env.config.effect_wipe_on);
                let eff_dur = if skip_fx { 0 } else { dur };
                self.events.push(VmEvent::Transition(TransitionSpec {
                    trans_type: *trans_type,
                    duration_ms: eff_dur,
                    mask_name,
                }));
                if eff_dur > 0 {
                    self.wait_state = VmWaitState::WaitingTransition {
                        duration_ms: eff_dur,
                    };
                }
            }
            OpCode::ClearLayer { layer } => {
                match *layer {
                    0 => {
                        self.pending_stage.bg_name = None;
                        self.pending_stage.sp_slots = [None, None, None];
                        self.pending_stage.bg_offset = [0, 0];
                        self.pending_stage.back_color = [0, 0, 0];
                        self.pending_stage.color_filter_bg = None;
                        self.pending_stage.color_filter_sp = [None, None, None];
                    }
                    2 => {
                        self.pending_stage.sp_slots[0] = None;
                        self.pending_stage.color_filter_sp[0] = None;
                    }
                    3 => {
                        self.pending_stage.sp_slots[1] = None;
                        self.pending_stage.color_filter_sp[1] = None;
                    }
                    4 => {
                        self.pending_stage.sp_slots[2] = None;
                        self.pending_stage.color_filter_sp[2] = None;
                    }
                    5 => {
                        self.pending_stage.sp_slots = [None, None, None];
                        self.pending_stage.color_filter_sp = [None, None, None];
                    }
                    7 => {
                        self.pending_stage.cg_name = None;
                        self.pending_stage.bg_offset = [0, 0];
                        self.pending_stage.color_filter_cg = None;
                    }
                    _ => {}
                }
            }
            OpCode::FadeOutBlack { duration_ms } => {
                let dur = if fast_skip || !env.config.effect_fade_on {
                    0
                } else if *duration_ms == 0 {
                    500
                } else {
                    *duration_ms
                };
                self.active_stage = self.pending_stage.clone();
                self.dirty.stage = true;
                self.events.push(VmEvent::FadeOutBlack { duration_ms: dur });
                if dur > 0 {
                    self.wait_state = VmWaitState::WaitingTransition { duration_ms: dur };
                }
            }
            OpCode::FadeInBlack { duration_ms } => {
                let dur = if fast_skip || !env.config.effect_fade_on {
                    0
                } else if *duration_ms == 0 {
                    500
                } else {
                    *duration_ms
                };
                self.clear_all_visuals([0, 0, 0]);
                self.events.push(VmEvent::FadeInBlack { duration_ms: dur });
                if dur > 0 {
                    self.wait_state = VmWaitState::WaitingTransition { duration_ms: dur };
                }
            }
            OpCode::InstantBlack => {
                self.active_stage = self.pending_stage.clone();
                self.dirty.stage = true;
                self.events.push(VmEvent::InstantBlack);
            }
            OpCode::FadeOutWhite { duration_ms } => {
                let dur = if fast_skip || !env.config.effect_fade_on {
                    0
                } else if *duration_ms == 0 {
                    500
                } else {
                    *duration_ms
                };
                self.active_stage = self.pending_stage.clone();
                self.dirty.stage = true;
                self.events.push(VmEvent::FadeOutWhite { duration_ms: dur });
                if dur > 0 {
                    self.wait_state = VmWaitState::WaitingTransition { duration_ms: dur };
                }
            }
            OpCode::FadeInWhite { duration_ms } => {
                let dur = if fast_skip || !env.config.effect_fade_on {
                    0
                } else if *duration_ms == 0 {
                    500
                } else {
                    *duration_ms
                };
                self.clear_all_visuals([255, 255, 255]);
                self.events.push(VmEvent::FadeInWhite { duration_ms: dur });
                if dur > 0 {
                    self.wait_state = VmWaitState::WaitingTransition { duration_ms: dur };
                }
            }
            OpCode::FlashWhite => {
                if !fast_skip {
                    self.events.push(VmEvent::FlashColor {
                        r: 255,
                        g: 255,
                        b: 255,
                    });
                }
            }
            OpCode::ShakeScreen => {
                if !fast_skip {
                    self.events.push(VmEvent::ShakeScreen);
                }
            }
            OpCode::SetSceneMode { mode } => {
                self.scene_mode = *mode;
            }
            OpCode::EndScript => {
                if self.is_recollection {
                    self.wait_state = VmWaitState::RecoEnded;
                } else {
                    self.wait_state = VmWaitState::ScriptEnded;
                }
            }
            OpCode::DisableMsgUI => {
                self.msg_ui_disabled = true;
                self.current_dialogue = None;
                self.dirty.dialogue = true;
                self.events.push(VmEvent::DisableMsgUi);
            }
            OpCode::GotoTitle => {
                self.wait_state = VmWaitState::AtTitle;
            }
            OpCode::SetScriptTag { tag } => {
                self.scene_tag = tag.clone();
            }
            OpCode::RecoCheckExit => {
                if self.is_recollection {
                    self.current_dialogue = None;
                    self.dirty.dialogue = true;
                    self.events.push(VmEvent::HideMsgWin);
                    self.wait_state = VmWaitState::RecoEnded;
                }
            }
            OpCode::UnlockReco => {
                if let Some(reco_idx) = GameTables::global().find_reco_idx(&self.script_name) {
                    if env.unlock_reco(reco_idx) {
                        self.dirty.env_changed = true;
                    }
                }
            }
            OpCode::RandVar { max_val, dst_var } => {
                let r = self.next_rand(*max_val);
                let idx = *dst_var as usize;
                if idx < VAR_COUNT {
                    self.vars[idx] = r;
                }
            }
            OpCode::PlayBGM {
                fmt: _,
                loop_mode,
                name,
            } => {
                let looping = *loop_mode == 0;
                self.audio.bgm_name = Some(name.clone());
                self.audio.bgm_loop = looping;
                self.events.push(VmEvent::PlayBgm {
                    name: name.clone(),
                    looping,
                });
            }
            OpCode::PlaySE { ch, name } => {
                let looping = *ch == 0;
                if looping {
                    self.audio.loop_se_name = Some(name.clone());
                }
                self.events.push(VmEvent::PlaySe {
                    ch: *ch,
                    name: name.clone(),
                    looping,
                });
            }
            OpCode::StopSE { ch } => {
                if *ch == 0 {
                    self.audio.loop_se_name = None;
                }
                self.events.push(VmEvent::StopSe { ch: *ch });
            }
            OpCode::TuneSystemOp { cat, sub } => match (*cat, *sub) {
                (0, 0) => {
                    // 选女主界面：记录精确返回点（此时 inst_idx 已指向 Op54(0,0) 后一条指令）
                    self.last_tune_heroine_return = Some((self.script_name.clone(), self.inst_idx));
                    self.dirty.tune = true;
                    self.wait_state = VmWaitState::WaitingTuneHeroine;
                }
                (0, 1) => {
                    // 3x12 调教指令盘界面
                    let h = self.vars[15].clamp(0, 2) as usize;
                    self.dirty.tune = true;
                    self.wait_state = VmWaitState::WaitingTuneNode { heroine_id: h };
                }
                (0, 2) => {
                    let h = self.vars[16];
                    self.vars[0] = self.count_tune_done(h, -1);
                }
                (0, 3) => {
                    let h = self.vars[16];
                    let lv = self.vars[17];
                    self.vars[0] = self.count_tune_done(h, lv);
                }
                (2, 0) => {
                    // 扩展模式入口 (0x14)
                    self.dirty.tune = true;
                }
                _ => {}
            },
            OpCode::StopBGM => {
                self.audio.bgm_name = None;
                self.events.push(VmEvent::StopBgm);
            }
            OpCode::Wait { units } => {
                if !fast_skip && *units > 0 {
                    self.wait_state = VmWaitState::WaitingTimer {
                        duration_ms: units.saturating_mul(100),
                    };
                }
            }
            OpCode::LayerColorFilter { layer, r, g, b } => {
                let col = Some([*r, *g, *b]);
                match *layer {
                    0 | 1 => self.pending_stage.color_filter_bg = col,
                    2 => self.pending_stage.color_filter_sp[0] = col,
                    3 => self.pending_stage.color_filter_sp[1] = col,
                    4 => self.pending_stage.color_filter_sp[2] = col,
                    5 => self.pending_stage.color_filter_sp = [col, col, col],
                    7 => self.pending_stage.color_filter_cg = col,
                    _ => {}
                }
            }
            OpCode::ScrollBG {
                dir,
                x0,
                y0,
                dist,
                speed,
            } => {
                let (end_x, end_y) = match *dir {
                    0 => (*x0, y0.saturating_sub(*dist)), // 向上移动偏移（实际内容下移或按正负 dist）
                    1 => (*x0, y0.saturating_add(*dist)),
                    2 => (x0.saturating_sub(*dist), *y0),
                    3 => (x0.saturating_add(*dist), *y0),
                    _ => (*x0, *y0),
                };
                // 实证：4 张竖向滚动图 y0=-(H-600) -> 0，dir=1(或0)，记录终点
                let target_y = if *y0 < 0 && *dist > 0 && (*dir == 0 || *dir == 1) {
                    y0.saturating_add(*dist).min(0)
                } else {
                    end_y
                };
                let req = ScrollRequest {
                    dir: *dir,
                    x0: *x0,
                    y0: *y0,
                    dist: *dist,
                    speed: *speed,
                };
                if fast_skip {
                    self.pending_stage.bg_offset = [end_x, target_y];
                    self.active_stage.bg_offset = [end_x, target_y];
                    self.dirty.stage = true;
                } else {
                    self.pending_stage.bg_offset = [end_x, target_y];
                    self.active_stage.bg_offset = [*x0, *y0];
                    self.dirty.stage = true;
                    self.events.push(VmEvent::ScrollBg(req.clone()));
                    self.wait_state = VmWaitState::WaitingScroll(req);
                }
            }
            OpCode::SetBGPos { x, y } => {
                self.pending_stage.bg_offset = [*x, *y];
                self.active_stage.bg_offset = [*x, *y];
                self.dirty.stage = true;
            }
            OpCode::EndFlagOp { cmd } => match *cmd {
                0 => {
                    self.vars[2] = if env.clear_all { 1 } else { 0 };
                }
                1 => {
                    env.clear_all = self.vars[2] == 1;
                    self.dirty.env_changed = true;
                }
                2 => {
                    env.happy_endings[0] = true;
                    self.dirty.env_changed = true;
                }
                3 => {
                    env.happy_endings[1] = true;
                    self.dirty.env_changed = true;
                }
                4 => {
                    env.happy_endings[2] = true;
                    self.dirty.env_changed = true;
                }
                5 => {
                    self.vars[0] = if env.happy_endings.iter().all(|&b| b) {
                        1
                    } else {
                        0
                    };
                }
                6 => {
                    env.bad_endings[0] = true;
                    self.dirty.env_changed = true;
                }
                7 => {
                    env.bad_endings[1] = true;
                    self.dirty.env_changed = true;
                }
                8 => {
                    env.bad_endings[2] = true;
                    self.dirty.env_changed = true;
                }
                9 => {
                    self.vars[0] = if env.bad_endings.iter().all(|&b| b) {
                        1
                    } else {
                        0
                    };
                }
                _ => {}
            },
            OpCode::StopVoice => {
                self.audio.current_voice = None;
                self.events.push(VmEvent::StopVoice);
            }
            OpCode::JumpLabelScr { lbl_id, scr_name } => {
                let lbl = repo.get_label(*lbl_id)?;
                self.load_script(repo, scr_name, lbl.target_pc)?;
            }
            OpCode::FlashColor { r, g, b } => {
                if !fast_skip {
                    self.events.push(VmEvent::FlashColor {
                        r: *r,
                        g: *g,
                        b: *b,
                    });
                }
            }
            OpCode::FillBackColor { r, g, b } => {
                self.pending_stage.back_color = [*r, *g, *b];
                self.pending_stage.bg_name = None;
                self.pending_stage.cg_name = None;
                self.pending_stage.sp_slots = [None, None, None];
                self.pending_stage.color_filter_bg = None;
                self.pending_stage.color_filter_sp = [None, None, None];
                self.pending_stage.color_filter_cg = None;
                self.active_stage = self.pending_stage.clone();
                self.dirty.stage = true;
            }
            OpCode::LoadPartSprite {
                slot,
                x,
                y,
                name,
                ext,
            } => {
                let idx = (*slot as usize).min(2);
                let ps = PartSpriteSlot {
                    slot: *slot,
                    name: name.clone(),
                    ext: ext.clone(),
                    x: *x,
                    y: *y,
                    alpha: 255,
                };
                self.pending_stage.part_sprites[idx] = Some(ps.clone());
                self.active_stage.part_sprites[idx] = Some(ps);
                self.dirty.stage = true;
            }
            OpCode::MovePartSprite { slot, dur, tx, ty } => {
                let idx = (*slot as usize).min(2);
                if let Some(ref mut ps) = self.active_stage.part_sprites[idx] {
                    ps.x = *tx;
                    ps.y = *ty;
                }
                if let Some(ref mut ps) = self.pending_stage.part_sprites[idx] {
                    ps.x = *tx;
                    ps.y = *ty;
                }
                self.events.push(VmEvent::PartSpriteMove {
                    slot: *slot,
                    dur: *dur,
                    tx: *tx,
                    ty: *ty,
                });
                self.dirty.stage = true;
            }
            OpCode::WaitPartSprite => {
                if !fast_skip {
                    self.wait_state = VmWaitState::WaitingPartSprite;
                }
            }
            OpCode::FreePartSprite { slot } => {
                let idx = (*slot as usize).min(2);
                self.pending_stage.part_sprites[idx] = None;
                self.active_stage.part_sprites[idx] = None;
                self.dirty.stage = true;
            }
            OpCode::FadePartSprite { slot, dur } => {
                self.events.push(VmEvent::PartSpriteFade {
                    slot: *slot,
                    dur: *dur,
                });
            }
            OpCode::LongShakeOn => {
                self.active_stage.long_shake = true;
                self.pending_stage.long_shake = true;
                self.dirty.stage = true;
            }
            OpCode::LongShakeOff => {
                self.active_stage.long_shake = false;
                self.pending_stage.long_shake = false;
                self.dirty.stage = true;
            }
            OpCode::SpriteShakeOn { layer } => {
                if let Some(idx) = sp_layer_to_slot(*layer as i8) {
                    self.active_stage.sp_shake[idx] = true;
                    self.pending_stage.sp_shake[idx] = true;
                    self.dirty.stage = true;
                }
            }
            OpCode::SpriteShakeOff { layer } => {
                if let Some(idx) = sp_layer_to_slot(*layer as i8) {
                    self.active_stage.sp_shake[idx] = false;
                    self.pending_stage.sp_shake[idx] = false;
                    self.dirty.stage = true;
                }
            }
            OpCode::MarkScrDone { scr_name } => {
                let target = match scr_name {
                    Some(s) if !s.is_empty() => s.as_str(),
                    _ => self.script_name.as_str(),
                };
                self.done_scripts
                    .insert(target.trim().trim_end_matches(".scr").to_ascii_lowercase());
            }
            OpCode::CheckScrDone { scr_name } => {
                self.vars[0] = if self.is_scr_done(scr_name) { 1 } else { 0 };
            }
        }
        Ok(())
    }

    fn clear_all_visuals(&mut self, back_color: [u8; 3]) {
        self.pending_stage.back_color = back_color;
        self.pending_stage.bg_name = None;
        self.pending_stage.cg_name = None;
        self.pending_stage.bg_offset = [0, 0];
        self.pending_stage.sp_slots = [None, None, None];
        self.pending_stage.color_filter_bg = None;
        self.pending_stage.color_filter_sp = [None, None, None];
        self.pending_stage.color_filter_cg = None;
        self.active_stage = self.pending_stage.clone();
        self.dirty.stage = true;
    }
}

fn sp_layer_to_slot(layer: i8) -> Option<usize> {
    match layer {
        2 => Some(0), // 中槽
        3 => Some(1), // 左槽
        4 => Some(2), // 右槽
        _ => None,
    }
}

fn render_dialogue(d: &DialogueLogical, db: &BilingualDb, env: &GlobalEnv) -> DialogueView {
    let lang = env.config.language;
    let speaker = if d.spk_off < 0 {
        String::new()
    } else {
        db.get_by_offset(d.spk_off as u32, lang)
    };
    let body = db.get_body(d.txt_idx, lang);
    let voice_playable = d.voice.as_ref().is_some_and(|v| {
        let g = voice_char_group(v);
        env.config.voice_master_on && !env.config.voice_mute && env.config.char_voice_enabled[g]
    });
    DialogueView {
        speaker,
        body,
        txt_idx: d.txt_idx,
        voice: d.voice.clone(),
        voice_playable,
        is_read: env.is_read(d.txt_idx),
    }
}
