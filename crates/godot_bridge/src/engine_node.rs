//! GdVmEngine — 面向 Godot 4.3 无状态哑终端的 GDExtension 唯一入口节点
//!
//! 严格遵守 `/gal2` 守则：
//! 1. 全部 `#[func]` 方法包裹 `std::panic::catch_unwind` 防火墙，杜绝跨 C ABI 闪退；
//! 2. 所有图像合图（SP_ 立绘底图+表情、CGW 白雾补丁）与 96 MiB LRU 全部在 Rust 侧闭环；
//! 3. 所有存档写盘经由 Rust 原子 `.tmp -> fsync -> .bak -> rename` 完成。

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::Arc;

use godot::prelude::*;
use serde::Serialize;

use gal_core::archive::TnhPak;
use gal_core::assets::{AssetManager, DEFAULT_LRU_BUDGET_BYTES};
use gal_core::save::{GlobalEnv, SaveManager, SystemConfig};
use gal_core::script::{BilingualDb, Language, ScriptRepo};
use gal_core::tables::GameTables;
use gal_core::vm::{
    ChoiceView, DialogueView, StageState, TorikoVm, TuneBoardView, VmEvent, VmWaitState,
};

struct EngineRuntime {
    assets: AssetManager,
    scripts: ScriptRepo,
    bilingual: BilingualDb,
    saves: SaveManager,
    env: GlobalEnv,
    vm: TorikoVm,
}

#[derive(Serialize)]
struct StepPayload {
    ok: bool,
    error: Option<String>,
    script_name: String,
    is_recollection: bool,
    msg_ui_disabled: bool,
    wait_state: VmWaitState,
    stage: StageState,
    stage_dirty: bool,
    dialogue: Option<DialogueView>,
    dialogue_dirty: bool,
    choices: Vec<ChoiceView>,
    choices_dirty: bool,
    tune_board: Option<TuneBoardView>,
    tune_remaining_points: i32,
    heroine_levels: [i32; 3],
    heroine_done_counts: [i32; 3],
    heroine_available_counts: [usize; 3],
    events: Vec<VmEvent>,
}

#[derive(Serialize)]
struct GalleryPayload<'a> {
    clear_all: bool,
    happy_endings: [bool; 3],
    bad_endings: [bool; 3],
    cg_unlocked: &'a [bool],
    reco_unlocked: &'a [bool],
    tables: &'a gal_core::tables::RawGameTables,
}

#[derive(Serialize)]
struct SaveSlotSummaryView {
    slot: usize,
    exists: bool,
    timestamp: String,
    script_name: String,
    speaker: String,
    preview_text: String,
    thumb_path: Option<String>,
}

/// Panic 防火墙辅助宏：捕获所有 panic 并转译为 godot_error!
macro_rules! guard_panic {
    ($fallback:expr, $body:expr) => {
        match catch_unwind(AssertUnwindSafe($body)) {
            Ok(v) => v,
            Err(payload) => {
                let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                    (*s).to_string()
                } else if let Some(s) = payload.downcast_ref::<String>() {
                    s.clone()
                } else {
                    "未知 Rust panic".to_string()
                };
                godot_error!("[GdVmEngine] 捕获 Panic 防火墙拦截: {}", msg);
                $fallback
            }
        }
    };
}

#[derive(GodotClass)]
#[class(base=Node)]
pub struct GdVmEngine {
    base: Base<Node>,
    rt: Option<EngineRuntime>,
}

#[godot_api]
impl INode for GdVmEngine {
    fn init(base: Base<Node>) -> Self {
        Self { base, rt: None }
    }
}

#[godot_api]
impl GdVmEngine {
    /// 挂载 BYOA `.tnhpak` 与存档目录（由 Godot 传入 `ProjectSettings.globalize_path(...)`）
    #[func]
    pub fn init_engine(&mut self, pak_path: GString, save_dir: GString) -> bool {
        guard_panic!(false, || {
            let pak_p = pak_path.to_string();
            let save_p = save_dir.to_string();
            let pak = match TnhPak::open(&pak_p) {
                Ok(p) => Arc::new(p),
                Err(e) => {
                    godot_error!("[GdVmEngine] 打开资产包失败 ({}): {e:#}", pak_p);
                    return false;
                }
            };
            let assets = match AssetManager::new(pak.clone(), DEFAULT_LRU_BUDGET_BYTES) {
                Ok(a) => a,
                Err(e) => {
                    godot_error!("[GdVmEngine] 初始化 AssetManager 失败: {e:#}");
                    return false;
                }
            };
            let scripts = match ScriptRepo::load_from_pak(&pak) {
                Ok(s) => s,
                Err(e) => {
                    godot_error!("[GdVmEngine] 加载 189 脚本失败: {e:#}");
                    return false;
                }
            };
            let bilingual = match BilingualDb::load_from_pak(&pak) {
                Ok(b) => b,
                Err(e) => {
                    godot_error!("[GdVmEngine] 加载双语库失败: {e:#}");
                    return false;
                }
            };
            let saves = match SaveManager::new(&save_p) {
                Ok(s) => s,
                Err(e) => {
                    godot_error!("[GdVmEngine] 初始化存档目录失败 ({}): {e:#}", save_p);
                    return false;
                }
            };
            let env = match saves.load_env() {
                Ok(e) => e,
                Err(e) => {
                    godot_error!("[GdVmEngine] 读取 env.json 失败，使用默认配置: {e:#}");
                    GlobalEnv::default()
                }
            };
            self.rt = Some(EngineRuntime {
                assets,
                scripts,
                bilingual,
                saves,
                env,
                vm: TorikoVm::new(),
            });
            true
        })
    }

    #[func]
    pub fn is_ready(&self) -> bool {
        self.rt.is_some()
    }

    #[func]
    pub fn start_from_logo(&mut self) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            match rt.vm.start_from_logo(&rt.scripts) {
                Ok(()) => true,
                Err(e) => {
                    godot_error!("[GdVmEngine] start_from_logo 失败: {e:#}");
                    false
                }
            }
        })
    }

    #[func]
    pub fn start_new_game(&mut self) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            match rt.vm.start_new_game(&rt.scripts) {
                Ok(()) => true,
                Err(e) => {
                    godot_error!("[GdVmEngine] start_new_game 失败: {e:#}");
                    false
                }
            }
        })
    }

    /// 本地直跳断点接口（支持 `--script` / `--block` 测试与回归）
    #[func]
    pub fn jump_to_script(&mut self, script_name: GString, pc: i64) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            rt.vm = TorikoVm::new();
            match rt.vm.load_script(&rt.scripts, &script_name.to_string(), pc.max(0) as u32) {
                Ok(()) => true,
                Err(e) => {
                    godot_error!("[GdVmEngine] jump_to_script 失败: {e:#}");
                    false
                }
            }
        })
    }

    #[func]
    pub fn start_recollection(&mut self, script_name: GString) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            match rt.vm.start_recollection(&rt.scripts, &script_name.to_string()) {
                Ok(()) => true,
                Err(e) => {
                    godot_error!("[GdVmEngine] start_recollection 失败: {e:#}");
                    false
                }
            }
        })
    }

    /// 驱动 VM 推进至下一个阻塞点，返回完整增量快照 JSON
    #[func]
    pub fn step(&mut self, fast_skip: bool) -> GString {
        guard_panic!(GString::from("{\"ok\":false,\"error\":\"panic\"}"), || {
            let Some(rt) = self.rt.as_mut() else {
                return GString::from("{\"ok\":false,\"error\":\"engine not initialized\"}");
            };
            let wait_state = match rt.vm.step_until_wait(&rt.scripts, &mut rt.env, fast_skip) {
                Ok(w) => w,
                Err(e) => {
                    godot_error!("[GdVmEngine] VM 执行错误: {e:#}");
                    let err_json = serde_json::json!({ "ok": false, "error": format!("{e:#}") });
                    return GString::from(err_json.to_string().as_str());
                }
            };
            if rt.vm.dirty.env_changed {
                if let Err(e) = rt.saves.save_env(&rt.env) {
                    godot_error!("[GdVmEngine] 自动保存 env.json 失败: {e:#}");
                }
                rt.vm.dirty.env_changed = false;
            }
            GString::from(build_step_json(rt, wait_state).as_str())
        })
    }

    /// 仅读取当前状态快照（不推进 PC；用于读档或热切语言后强制刷新画面）
    #[func]
    pub fn get_state_json(&mut self) -> GString {
        guard_panic!(GString::from("{\"ok\":false}"), || {
            let Some(rt) = self.rt.as_mut() else {
                return GString::from("{\"ok\":false}");
            };
            let ws = rt.vm.wait_state.clone();
            GString::from(build_step_json(rt, ws).as_str())
        })
    }

    #[func]
    pub fn advance(&mut self) {
        guard_panic!((), || {
            if let Some(rt) = self.rt.as_mut() {
                rt.vm.advance();
            }
        });
    }

    #[func]
    pub fn select_choice(&mut self, choice_val: i32) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            match rt.vm.select_choice(choice_val as u8) {
                Ok(()) => true,
                Err(e) => {
                    godot_error!("[GdVmEngine] select_choice 失败: {e:#}");
                    false
                }
            }
        })
    }

    #[func]
    pub fn select_tune_heroine(&mut self, heroine_id: i32) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            match rt.vm.select_tune_heroine(heroine_id as usize) {
                Ok(()) => true,
                Err(e) => {
                    godot_error!("[GdVmEngine] select_tune_heroine 失败: {e:#}");
                    false
                }
            }
        })
    }

    #[func]
    pub fn select_tune_node(&mut self, node_idx: i32) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            match rt.vm.select_tune_node(&rt.scripts, node_idx as usize) {
                Ok(()) => true,
                Err(e) => {
                    godot_error!("[GdVmEngine] select_tune_node 失败: {e:#}");
                    false
                }
            }
        })
    }

    #[func]
    pub fn return_to_tune_heroine(&mut self) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            match rt.vm.return_to_tune_heroine(&rt.scripts) {
                Ok(()) => true,
                Err(e) => {
                    godot_error!("[GdVmEngine] return_to_tune_heroine 失败: {e:#}");
                    false
                }
            }
        })
    }

    #[func]
    pub fn set_cgw_shield(&mut self, enabled: bool) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            rt.vm.set_cgw_shield(enabled);
            true
        })
    }

    // ========================================================================
    // 图像与音频资源解码输出（配合 Godot 复用 ImageTexture.update()）
    // ========================================================================
    #[func]
    pub fn get_bg_image(&self, name: GString) -> Dictionary {
        guard_panic!(Dictionary::new(), || {
            let Some(rt) = self.rt.as_ref() else {
                return make_err_img_dict();
            };
            match rt.assets.get_bg_rgba(&name.to_string()) {
                Ok(img) => make_rgba_dict(img.width, img.height, &img.pixels),
                Err(e) => {
                    godot_error!("[GdVmEngine] get_bg_image({}) 失败: {e:#}", name);
                    make_err_img_dict()
                }
            }
        })
    }

    #[func]
    pub fn get_mask_image(&self, name: GString) -> Dictionary {
        guard_panic!(Dictionary::new(), || {
            let Some(rt) = self.rt.as_ref() else {
                return make_err_img_dict();
            };
            match rt.assets.get_mask_gray8(&name.to_string()) {
                Ok(img) => make_gray_dict(img.width, img.height, &img.pixels),
                Err(e) => {
                    godot_error!("[GdVmEngine] get_mask_image({}) 失败: {e:#}", name);
                    make_err_img_dict()
                }
            }
        })
    }

    #[func]
    pub fn get_cg_image(&self, name: GString, use_cgw: bool) -> Dictionary {
        guard_panic!(Dictionary::new(), || {
            let Some(rt) = self.rt.as_ref() else {
                return make_err_img_dict();
            };
            match rt.assets.get_cg_rgba(&name.to_string(), use_cgw) {
                Ok(img) => make_rgba_dict(img.width, img.height, &img.pixels),
                Err(e) => {
                    godot_error!("[GdVmEngine] get_cg_image({}, cgw={}) 失败: {e:#}", name, use_cgw);
                    make_err_img_dict()
                }
            }
        })
    }

    #[func]
    pub fn get_sp_image(&self, code: GString) -> Dictionary {
        guard_panic!(Dictionary::new(), || {
            let Some(rt) = self.rt.as_ref() else {
                return make_err_img_dict();
            };
            match rt.assets.get_sp_rgba(&code.to_string()) {
                Ok(img) => make_rgba_dict(img.width, img.height, &img.pixels),
                Err(e) => {
                    godot_error!("[GdVmEngine] get_sp_image({}) 失败: {e:#}", code);
                    make_err_img_dict()
                }
            }
        })
    }

    #[func]
    pub fn get_parts_image(&self, name: GString) -> Dictionary {
        guard_panic!(Dictionary::new(), || {
            let Some(rt) = self.rt.as_ref() else {
                return make_err_img_dict();
            };
            let n = name.to_string();
            match rt.assets.get_parts_rgba(&n) {
                Ok(img) => {
                    let mut d = make_rgba_dict(img.width, img.height, &img.pixels);
                    if let Some(meta) = rt.assets.get_parts_meta(&n) {
                        if let Ok(s) = serde_json::to_string(meta) {
                            d.set("meta_json", GString::from(s.as_str()));
                        }
                    }
                    d
                }
                Err(e) => {
                    godot_error!("[GdVmEngine] get_parts_image({}) 失败: {e:#}", n);
                    make_err_img_dict()
                }
            }
        })
    }

    #[func]
    pub fn get_font_bytes(&self) -> PackedByteArray {
        guard_panic!(PackedByteArray::new(), || {
            let Some(rt) = self.rt.as_ref() else {
                return PackedByteArray::new();
            };
            match rt.assets.get_font_bytes() {
                Ok(b) => PackedByteArray::from(b),
                Err(_) => PackedByteArray::new(),
            }
        })
    }

    #[func]
    pub fn get_font_meta_json(&self) -> GString {
        guard_panic!(GString::from("{}"), || {
            let Some(rt) = self.rt.as_ref() else {
                return GString::from("{}");
            };
            let s = serde_json::to_string(&rt.assets.font_meta).unwrap_or_else(|_| "{}".into());
            GString::from(s.as_str())
        })
    }

    #[func]
    pub fn get_bgm_ogg(&self, name: GString) -> PackedByteArray {
        guard_panic!(PackedByteArray::new(), || {
            let Some(rt) = self.rt.as_ref() else {
                return PackedByteArray::new();
            };
            rt.assets
                .get_bgm_ogg(&name.to_string())
                .map(PackedByteArray::from)
                .unwrap_or_default()
        })
    }

    #[func]
    pub fn get_se_ogg(&self, name: GString) -> PackedByteArray {
        guard_panic!(PackedByteArray::new(), || {
            let Some(rt) = self.rt.as_ref() else {
                return PackedByteArray::new();
            };
            rt.assets
                .get_se_ogg(&name.to_string())
                .map(PackedByteArray::from)
                .unwrap_or_default()
        })
    }

    #[func]
    pub fn get_voice_ogg(&self, name: GString) -> PackedByteArray {
        guard_panic!(PackedByteArray::new(), || {
            let Some(rt) = self.rt.as_ref() else {
                return PackedByteArray::new();
            };
            rt.assets
                .get_voice_ogg(&name.to_string())
                .map(PackedByteArray::from)
                .unwrap_or_default()
        })
    }

    // ========================================================================
    // 双语热切、配置、履历、鉴赏与原子存档
    // ========================================================================
    #[func]
    pub fn get_language(&self) -> GString {
        guard_panic!(GString::from("zh"), || {
            let Some(rt) = self.rt.as_ref() else {
                return GString::from("zh");
            };
            match rt.env.config.language {
                Language::ZhCn => GString::from("zh"),
                Language::JaJp => GString::from("ja"),
            }
        })
    }

    #[func]
    pub fn set_language(&mut self, lang: GString) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            rt.env.config.language = match lang.to_string().to_ascii_lowercase().as_str() {
                "ja" | "jp" | "ja_jp" | "jajp" => Language::JaJp,
                _ => Language::ZhCn,
            };
            rt.vm.dirty.dialogue = true;
            rt.vm.dirty.choices = true;
            let _ = rt.saves.save_env(&rt.env);
            true
        })
    }

    #[func]
    pub fn get_config_json(&self) -> GString {
        guard_panic!(GString::from("{}"), || {
            let Some(rt) = self.rt.as_ref() else {
                return GString::from("{}");
            };
            let s = serde_json::to_string(&rt.env.config).unwrap_or_else(|_| "{}".into());
            GString::from(s.as_str())
        })
    }

    #[func]
    pub fn set_config_json(&mut self, json: GString) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            let cfg: SystemConfig = match serde_json::from_str(&json.to_string()) {
                Ok(c) => c,
                Err(e) => {
                    godot_error!("[GdVmEngine] 解析配置 JSON 失败: {e}");
                    return false;
                }
            };
            rt.env.config = cfg;
            rt.vm.dirty.dialogue = true;
            rt.vm.dirty.choices = true;
            rt.saves.save_env(&rt.env).is_ok()
        })
    }

    #[func]
    pub fn get_backlog_json(&self) -> GString {
        guard_panic!(GString::from("[]"), || {
            let Some(rt) = self.rt.as_ref() else {
                return GString::from("[]");
            };
            let list = rt.vm.backlog_views(&rt.bilingual, &rt.env);
            let s = serde_json::to_string(&list).unwrap_or_else(|_| "[]".into());
            GString::from(s.as_str())
        })
    }

    #[func]
    pub fn get_gallery_json(&self) -> GString {
        guard_panic!(GString::from("{}"), || {
            let Some(rt) = self.rt.as_ref() else {
                return GString::from("{}");
            };
            let payload = GalleryPayload {
                clear_all: rt.env.clear_all,
                happy_endings: rt.env.happy_endings,
                bad_endings: rt.env.bad_endings,
                cg_unlocked: &rt.env.cg_unlocked,
                reco_unlocked: &rt.env.reco_unlocked,
                tables: &GameTables::global().raw,
            };
            let s = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
            GString::from(s.as_str())
        })
    }

    #[func]
    pub fn unlock_all_gallery(&mut self) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            rt.env.unlock_all_gallery();
            rt.saves.save_env(&rt.env).is_ok()
        })
    }

    #[func]
    pub fn import_original_env_ini(&mut self, env_ini_path: GString) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            let bytes = match std::fs::read(Path::new(&env_ini_path.to_string())) {
                Ok(b) => b,
                Err(_) => return false,
            };
            if rt.env.import_original_env_ini(&bytes).is_err() {
                return false;
            }
            rt.saves.save_env(&rt.env).is_ok()
        })
    }

    #[func]
    pub fn save_slot(&self, slot: i32, timestamp: GString, thumb_png: PackedByteArray) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_ref() else {
                return false;
            };
            if slot <= 0 {
                return false;
            }
            let snap = rt.vm.create_snapshot(&rt.scripts, timestamp.to_string());
            let png_slice = thumb_png.as_slice();
            let thumb = if png_slice.is_empty() {
                None
            } else {
                Some(png_slice)
            };
            match rt.saves.save_slot(slot as usize, &snap, thumb) {
                Ok(()) => true,
                Err(e) => {
                    godot_error!("[GdVmEngine] save_slot({}) 失败: {e:#}", slot);
                    false
                }
            }
        })
    }

    #[func]
    pub fn load_slot(&mut self, slot: i32) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            if slot <= 0 {
                return false;
            }
            match rt.saves.load_slot(slot as usize) {
                Ok(Some(snap)) => rt.vm.restore_snapshot(&rt.scripts, &snap).is_ok(),
                _ => false,
            }
        })
    }

    #[func]
    pub fn list_save_slots_json(&self, page: i32) -> GString {
        guard_panic!(GString::from("[]"), || {
            let Some(rt) = self.rt.as_ref() else {
                return GString::from("[]");
            };
            let lang = rt.env.config.language;
            let raw = rt.saves.list_slot_summaries(page.max(0) as usize);
            let views: Vec<SaveSlotSummaryView> = raw
                .into_iter()
                .map(|s| {
                    let speaker = if s.exists && s.preview_spk_off >= 0 {
                        rt.bilingual.get_by_offset(s.preview_spk_off as u32, lang)
                    } else {
                        String::new()
                    };
                    let preview_text = if s.exists {
                        s.preview_txt_idx
                            .map(|id| rt.bilingual.get_body(id, lang).replace('\n', " "))
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    SaveSlotSummaryView {
                        slot: s.slot,
                        exists: s.exists,
                        timestamp: s.timestamp,
                        script_name: s.script_name,
                        speaker,
                        preview_text,
                        thumb_path: s.thumb_path,
                    }
                })
                .collect();
            let s = serde_json::to_string(&views).unwrap_or_else(|_| "[]".into());
            GString::from(s.as_str())
        })
    }

    #[func]
    pub fn quick_save(&self, timestamp: GString) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_ref() else {
                return false;
            };
            let snap = rt.vm.create_snapshot(&rt.scripts, timestamp.to_string());
            rt.saves.save_qsave(&snap).is_ok()
        })
    }

    #[func]
    pub fn quick_load(&mut self) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            match rt.saves.load_qsave() {
                Ok(Some(snap)) => rt.vm.restore_snapshot(&rt.scripts, &snap).is_ok(),
                _ => false,
            }
        })
    }

    #[func]
    pub fn has_quick_save(&self) -> bool {
        guard_panic!(false, || {
            self.rt
                .as_ref()
                .is_some_and(|rt| rt.saves.qsave_path().exists())
        })
    }

    #[func]
    pub fn sel_save(&self, timestamp: GString) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_ref() else {
                return false;
            };
            let snap = rt.vm.create_snapshot(&rt.scripts, timestamp.to_string());
            rt.saves.save_selsave(&snap).is_ok()
        })
    }

    #[func]
    pub fn sel_load(&mut self) -> bool {
        guard_panic!(false, || {
            let Some(rt) = self.rt.as_mut() else {
                return false;
            };
            match rt.saves.load_selsave() {
                Ok(Some(snap)) => rt.vm.restore_snapshot(&rt.scripts, &snap).is_ok(),
                _ => false,
            }
        })
    }

    #[func]
    pub fn has_sel_save(&self) -> bool {
        guard_panic!(false, || {
            self.rt
                .as_ref()
                .is_some_and(|rt| rt.saves.selsave_path().exists())
        })
    }

    #[func]
    pub fn get_lru_stats_json(&self) -> GString {
        guard_panic!(GString::from("{}"), || {
            let Some(rt) = self.rt.as_ref() else {
                return GString::from("{}");
            };
            let v = serde_json::json!({
                "used_bytes": rt.assets.lru_used_bytes(),
                "budget_bytes": rt.assets.lru_budget_bytes(),
            });
            GString::from(v.to_string().as_str())
        })
    }

    #[func]
    pub fn clear_image_cache(&self) {
        guard_panic!((), || {
            if let Some(rt) = self.rt.as_ref() {
                rt.assets.clear_cache();
            }
        });
    }
}

fn build_step_json(rt: &mut EngineRuntime, wait_state: VmWaitState) -> String {
    let tune_board = match wait_state {
        VmWaitState::WaitingTuneNode { heroine_id } => rt.vm.get_tune_board(heroine_id).ok(),
        _ => None,
    };
    let events = std::mem::take(&mut rt.vm.events);
    let stage_dirty = std::mem::replace(&mut rt.vm.dirty.stage, false);
    let dialogue_dirty = std::mem::replace(&mut rt.vm.dirty.dialogue, false);
    let choices_dirty = std::mem::replace(&mut rt.vm.dirty.choices, false);
    rt.vm.dirty.tune = false;

    let payload = StepPayload {
        ok: true,
        error: None,
        script_name: rt.vm.script_name.clone(),
        is_recollection: rt.vm.is_recollection,
        msg_ui_disabled: rt.vm.msg_ui_disabled,
        wait_state,
        stage: rt.vm.active_stage.clone(),
        stage_dirty,
        dialogue: rt.vm.current_dialogue_view(&rt.bilingual, &rt.env),
        dialogue_dirty,
        choices: rt
            .vm
            .current_choice_views(&rt.bilingual, rt.env.config.language),
        choices_dirty,
        tune_board,
        tune_remaining_points: rt.vm.vars[18],
        heroine_levels: [rt.vm.vars[12], rt.vm.vars[13], rt.vm.vars[14]],
        heroine_done_counts: [
            rt.vm.count_tune_done(0, -1),
            rt.vm.count_tune_done(1, -1),
            rt.vm.count_tune_done(2, -1),
        ],
        heroine_available_counts: [
            rt.vm.count_tune_available(0),
            rt.vm.count_tune_available(1),
            rt.vm.count_tune_available(2),
        ],
        events,
    };
    serde_json::to_string(&payload).unwrap_or_else(|_| "{\"ok\":false}".into())
}

fn make_err_img_dict() -> Dictionary {
    let mut d = Dictionary::new();
    d.set("ok", false);
    d
}

fn make_rgba_dict(w: u32, h: u32, pixels: &[u8]) -> Dictionary {
    let mut d = Dictionary::new();
    d.set("ok", true);
    d.set("w", w as i32);
    d.set("h", h as i32);
    d.set("format", "RGBA8");
    d.set("data", PackedByteArray::from(pixels));
    d
}

fn make_gray_dict(w: u32, h: u32, pixels: &[u8]) -> Dictionary {
    let mut d = Dictionary::new();
    d.set("ok", true);
    d.set("w", w as i32);
    d.set("h", h as i32);
    d.set("format", "L8");
    d.set("data", PackedByteArray::from(pixels));
    d
}
