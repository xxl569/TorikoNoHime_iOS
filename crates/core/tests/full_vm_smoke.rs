//! Batch 2B 硬核 CLI 极速冒烟测试（无 GUI 1 秒级覆盖全 189 脚本、6 结局拓扑、
//! 调律盘纵横依赖、96 MiB LRU、SP_/CGW 内存合图与原子 `.tmp+fsync+.bak` 存档恢复）

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use gal_core::archive::TnhPak;
use gal_core::assets::{AssetManager, DecodedLruCache, CachedAsset, RgbaImage};
use gal_core::save::{GlobalEnv, SaveManager};
use gal_core::script::{BilingualDb, Language, OpCode, ScriptRepo};
use gal_core::tables::GameTables;
use gal_core::vm::{TorikoVm, TuneNodeStatus, VmWaitState};

fn pak_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("assets_out")
        .join("toriko.tnhpak")
}

/// 1. 校验全部 189 个脚本零误差解析、所有 Jump/JumpLabel 目标 PC 合法、
///    所有正式脚本的 BG/CG/SP/BGM/SE/VOI 引用 100% 命中资产包
#[test]
fn test_all_189_scripts_parse_and_asset_refs() {
    let t0 = Instant::now();
    let pak = Arc::new(TnhPak::open(pak_path()).expect("打开 toriko.tnhpak 失败"));
    let repo = ScriptRepo::load_from_pak(&pak).expect("加载 189 脚本失败");
    let db = BilingualDb::load_from_pak(&pak).expect("加载双语库失败");
    let assets = AssetManager::new(pak.clone(), 96 * 1024 * 1024).expect("初始化 AssetManager 失败");

    assert_eq!(repo.scripts.len(), 189);
    assert_eq!(repo.labels.len(), 45);
    assert_eq!(db.entry_count(), 19_623);

    let mut total_insts = 0usize;
    let mut total_dialogues = 0usize;

    for (name, scr) in &repo.scripts {
        let is_test_scr = name == "test";
        for inst in &scr.insts {
            total_insts += 1;
            match &inst.op {
                OpCode::Jump { target_pc }
                | OpCode::JumpIfEq { target_pc, .. }
                | OpCode::JumpIfNe { target_pc, .. }
                | OpCode::JumpIfGt { target_pc, .. }
                | OpCode::JumpIfLt { target_pc, .. } => {
                    scr.find_pc(*target_pc)
                        .unwrap_or_else(|e| panic!("脚本 {name} 跳转目标无效: {e}"));
                }
                OpCode::JumpLabelScr { lbl_id, scr_name } => {
                    let lbl = repo.get_label(*lbl_id).expect("label 越界");
                    let target_scr = repo.get(scr_name).expect("目标脚本不存在");
                    target_scr
                        .find_pc(lbl.target_pc)
                        .expect("label 对应目标脚本偏移无效");
                }
                OpCode::ChangeScript { name: target } => {
                    if !is_test_scr {
                        repo.get(target)
                            .unwrap_or_else(|e| panic!("ChangeScript 目标不存在 ({name} -> {target}): {e}"));
                    }
                }
                OpCode::ShowText {
                    spk_off,
                    txt_idx,
                    voice,
                } => {
                    total_dialogues += 1;
                    let body_cn = db.get_body(*txt_idx, Language::ZhCn);
                    let body_jp = db.get_body(*txt_idx, Language::JaJp);
                    assert!(!body_jp.is_empty(), "{name}: txt_idx={txt_idx} 日文为空");
                    assert!(!body_cn.is_empty(), "{name}: txt_idx={txt_idx} 中文为空");
                    if *spk_off >= 0 {
                        let spk_cn = db.get_by_offset(*spk_off as u32, Language::ZhCn);
                        assert!(!spk_cn.is_empty(), "{name}: spk_off=0x{:X} 人名为空", spk_off);
                    }
                    if let Some(v) = voice {
                        if !is_test_scr {
                            assets
                                .get_voice_ogg(v)
                                .unwrap_or_else(|e| panic!("{name}: 语音缺失 {v}: {e}"));
                        }
                    }
                }
                OpCode::ChoiceAdd { tblstr_off, .. } => {
                    let label = db.get_by_offset(*tblstr_off, Language::ZhCn);
                    assert!(!label.is_empty(), "{name}: 选项文本偏移 0x{:X} 为空", tblstr_off);
                }
                OpCode::LoadImage { layer, name: img } if !is_test_scr => match *layer {
                    0 | 8 => {
                        let key = format!("bg/{img}.bg_");
                        assert!(pak.get_entry(&key).is_some(), "{name}: 缺少 BG/Mask {key}");
                    }
                    7 => {
                        let key = format!("cg/{img}.cg_");
                        assert!(pak.get_entry(&key).is_some(), "{name}: 缺少 CG {key}");
                    }
                    2 | 3 | 4 => {
                        let (_, base, face) = gal_core::assets::resolve_sp_code(img)
                            .unwrap_or_else(|| panic!("{name}: 无法解析 SP 代码 {img}"));
                        assert!(assets.sp_meta.contains_key(&base), "{name}: 缺少底图 {base}");
                        if let Some(f) = face {
                            assert!(assets.sp_meta.contains_key(&f), "{name}: 缺少面部 {f}");
                        }
                    }
                    _ => {}
                },
                OpCode::PlayBGM { name: bgm, .. } if !is_test_scr => {
                    assets
                        .get_bgm_ogg(bgm)
                        .unwrap_or_else(|e| panic!("{name}: BGM 缺失 {bgm}: {e}"));
                }
                OpCode::PlaySE { name: se, .. } if !is_test_scr => {
                    assets
                        .get_se_ogg(se)
                        .unwrap_or_else(|e| panic!("{name}: SE 缺失 {se}: {e}"));
                }
                _ => {}
            }
        }
    }

    assert_eq!(total_insts, 35_104);
    assert_eq!(total_dialogues, 19_402);
    println!(
        "[smoke] 189 脚本全量指令({total_insts})与资产引用校验 PASS ({:.2}s)",
        t0.elapsed().as_secs_f64()
    );
}

/// 2. 逐个无 GUI 空跑全部 189 个脚本（快进自动选分支/调律），确认无崩溃、无死循环、
///    并专门跑通 3 Happy + 3 Bad 共 6 条主结局脚本，验证 `Op5C` 全部 6 个结局位正确点亮
#[test]
fn test_dry_run_all_189_scripts_and_6_endings() {
    let t0 = Instant::now();
    let pak = Arc::new(TnhPak::open(pak_path()).expect("打开资产包失败"));
    let repo = ScriptRepo::load_from_pak(&pak).expect("加载脚本失败");
    let mut env = GlobalEnv::default();

    // A. 遍历全部 189 个脚本作为起点，对二选一分支分别走第 0 项与第 1 项两轮空跑（覆盖射精位置等差分分支）
    let mut script_names: Vec<String> = repo.scripts.keys().cloned().collect();
    script_names.sort();

    for branch_pick in [0usize, 1usize] {
        for name in &script_names {
            let mut vm = TorikoVm::new();
            vm.load_script(&repo, name, 0).unwrap();
            let mut steps = 0usize;
            while steps < 4_000 {
                steps += 1;
                let ws = vm
                    .step_until_wait(&repo, &mut env, true)
                    .unwrap_or_else(|e| panic!("空跑脚本 {name} (branch={branch_pick}) 报错: {e:#}"));
                match ws {
                    VmWaitState::WaitingDialogue
                    | VmWaitState::WaitingTimer { .. }
                    | VmWaitState::WaitingTransition { .. }
                    | VmWaitState::WaitingScroll(_)
                    | VmWaitState::WaitingMovie { .. }
                    | VmWaitState::WaitingPartSprite => vm.advance(),
                    VmWaitState::WaitingChoice => {
                        let items = &vm.pending_choices.as_ref().unwrap().items;
                        let pick = items[branch_pick.min(items.len() - 1)].choice_val;
                        vm.select_choice(pick).unwrap();
                    }
                    VmWaitState::WaitingTuneHeroine => {
                        let pick_h = (0..3).find(|&h| vm.count_tune_available(h) > 0).unwrap_or(0);
                        vm.select_tune_heroine(pick_h).unwrap();
                    }
                    VmWaitState::WaitingTuneNode { heroine_id } => {
                        let board = vm.get_tune_board(heroine_id).unwrap();
                        if let Some(avail) = board.nodes.iter().find(|n| n.status == TuneNodeStatus::Available) {
                            vm.select_tune_node(&repo, avail.idx).unwrap();
                        } else {
                            break;
                        }
                    }
                    VmWaitState::AtTitle | VmWaitState::RecoEnded | VmWaitState::ScriptEnded => break,
                    VmWaitState::Running => {}
                }
            }
        }
    }

    // B. 精准验证 6 条主结局（3 Happy + 3 Bad）与 Op5C 全部结局位
    let mut end_env = GlobalEnv::default();
    let ending_scripts = [
        "01_リディア_ハッピー_03",
        "02_ヒルダ_ハッピー_03",
        "03_エレノア_ハッピー_03",
        "01_リディア_バッド_03",
        "02_ヒルダ_バッド_04",
        "03_エレノア_バッド_03",
    ];
    for scr in &ending_scripts {
        let mut vm = TorikoVm::new();
        vm.load_script(&repo, scr, 0).unwrap();
        for _ in 0..2_000 {
            let ws = vm.step_until_wait(&repo, &mut end_env, true).unwrap();
            match ws {
                VmWaitState::WaitingDialogue => vm.advance(),
                VmWaitState::AtTitle | VmWaitState::ScriptEnded => break,
                _ => vm.advance(),
            }
        }
    }
    assert_eq!(end_env.happy_endings, [true, true, true], "3 Happy 结局位未全亮");
    assert_eq!(end_env.bad_endings, [true, true, true], "3 Bad 结局位未全亮");

    // 验证 581 CG 与 67 H 回想在全量跑过 189 脚本后已全部解锁
    let cg_cnt = env.cg_unlocked.iter().filter(|&&b| b).count();
    let reco_cnt = env.reco_unlocked.iter().filter(|&&b| b).count();
    assert_eq!(cg_cnt, 581, "空跑全脚本后 581 CG 解锁数不完整: {cg_cnt}");
    assert_eq!(reco_cnt, 67, "空跑全脚本后 67 回想解锁数不完整: {reco_cnt}");
    println!(
        "[smoke] 全 189 脚本空跑 + 6 结局位 + 581 CG + 67 回想解锁 PASS ({:.2}s)",
        t0.elapsed().as_secs_f64()
    );
}

/// 3. 调律盘 3×12 纵横树形前置依赖、阶段门槛与 CountTuneDone 精确校验
#[test]
fn test_tune_board_tree_rules_and_counts() {
    let mut vm = TorikoVm::new();
    vm.vars[12] = 0; // リディア阶段 0
    vm.vars[18] = 20;

    // 阶段 0 时，仅 a1(idx=0, req=0) 可选，其余全锁
    let b0 = vm.get_tune_board(0).unwrap();
    assert_eq!(b0.nodes[0].status, TuneNodeStatus::Available);
    assert!(b0.nodes[1..].iter().all(|n| n.status == TuneNodeStatus::Locked));

    // 完成 a1 且升到阶段 1 -> a2(1) 与 b1(3) 同时解锁，b2(4) 因前置 b1 未完仍锁定
    vm.done_scripts.insert("01_リディア_調教_01".to_string());
    vm.vars[12] = 1;
    let b1 = vm.get_tune_board(0).unwrap();
    assert_eq!(b1.nodes[0].status, TuneNodeStatus::Completed);
    assert_eq!(b1.nodes[1].status, TuneNodeStatus::Available);
    assert_eq!(b1.nodes[3].status, TuneNodeStatus::Available);
    assert_eq!(b1.nodes[4].status, TuneNodeStatus::Locked);
    assert_eq!(vm.count_tune_done(0, -1), 1);
    assert_eq!(vm.count_tune_done(0, 0), 1);
    assert_eq!(vm.count_tune_done(0, 1), 0);

    // 完成 b1 -> b2(4) 解锁，c1(6, req=2) 因阶段不足仍锁定
    vm.done_scripts.insert("01_リディア_調教_04".to_string());
    let b2 = vm.get_tune_board(0).unwrap();
    assert_eq!(b2.nodes[4].status, TuneNodeStatus::Available);
    assert_eq!(b2.nodes[6].status, TuneNodeStatus::Locked);
    assert_eq!(vm.count_tune_done(0, -1), 2);
    assert_eq!(vm.count_tune_done(0, 1), 1);
    assert_eq!(vm.count_tune_done(-1, -1), 2);
}

/// 4. 验证 96 MiB 解码字节 LRU 严格水位控制、SP_ 内存合图与 CGW 白雾补丁内存合图
#[test]
fn test_lru_budget_and_memory_compositing() {
    // A. 验证 96 MiB 硬限淘汰
    let budget = 8 * 1024 * 1024; // 用 8 MiB 测试严格淘汰
    let mut lru = DecodedLruCache::new(budget);
    for i in 0..10 {
        let img = Arc::new(RgbaImage {
            width: 800,
            height: 600,
            pixels: vec![i as u8; 800 * 600 * 4], // ~1.83 MiB
        });
        lru.insert(format!("k{i}"), CachedAsset::Rgba(img));
        assert!(
            lru.used_bytes() <= budget,
            "LRU 越界: {} > {}",
            lru.used_bytes(),
            budget
        );
    }
    assert!(lru.len() <= 4);

    // B. 实测 SP_ 内存合图（含服装 A `elea002`）与 CGW 白雾内存合图差异
    let pak = Arc::new(TnhPak::open(pak_path()).expect("打开资产包失败"));
    let assets = AssetManager::new(pak, 96 * 1024 * 1024).unwrap();

    let sp_base = assets.get_sp_rgba("ele0000").unwrap();
    let sp_face = assets.get_sp_rgba("ele0001").unwrap();
    let sp_alt = assets.get_sp_rgba("elea002").unwrap();
    assert_eq!((sp_base.width, sp_base.height), (800, 600));
    assert_eq!((sp_face.width, sp_face.height), (800, 600));
    assert_eq!((sp_alt.width, sp_alt.height), (800, 600));
    assert_ne!(sp_base.pixels, sp_face.pixels, "面部表情差分未合入底图");
    assert_ne!(sp_face.pixels, sp_alt.pixels, "服装 A 底图未切换");

    // 找一张带 CGW 补丁的 H-CG 验证内存合图产生真实白雾差异
    let patched_cg = assets
        .cgw_patches
        .iter()
        .find(|(_, m)| !m.identical)
        .map(|(k, _)| k.clone())
        .unwrap();
    let cg_raw = assets.get_cg_rgba(&patched_cg, false).unwrap();
    let cg_shield = assets.get_cg_rgba(&patched_cg, true).unwrap();
    assert_ne!(cg_raw.pixels, cg_shield.pixels, "CGW 白雾补丁未生效");

    // 校验 2 张灰度遮罩无损 PNG
    let m1 = assets.get_mask_gray8("左下から右上へ").unwrap();
    let m2 = assets.get_mask_gray8("両断２").unwrap();
    assert_eq!((m1.width, m1.height, m1.pixels.len()), (800, 600, 480_000));
    assert_eq!((m2.width, m2.height, m2.pixels.len()), (800, 600, 480_000));
}

/// 5. 验证原子存档 (`.tmp -> fsync -> .bak -> rename`)、主档损坏 `.bak` 自动兜底与跨语种互通
#[test]
fn test_atomic_save_bak_recovery_and_bilingual_interop() {
    let pak = Arc::new(TnhPak::open(pak_path()).unwrap());
    let repo = ScriptRepo::load_from_pak(&pak).unwrap();
    let db = BilingualDb::load_from_pak(&pak).unwrap();

    let tmp_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("target")
        .join("test_saves_batch2b");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    let saves = SaveManager::new(&tmp_dir).unwrap();

    let mut env = GlobalEnv::default();
    env.config.language = Language::ZhCn;
    let mut vm = TorikoVm::new();
    vm.load_script(&repo, "05_共通_ＯＰ_01", 0).unwrap();
    // 推进到第 5 句对白
    for _ in 0..5 {
        let ws = vm.step_until_wait(&repo, &mut env, true).unwrap();
        if ws == VmWaitState::WaitingDialogue {
            vm.advance();
        }
    }
    let _ = vm.step_until_wait(&repo, &mut env, true).unwrap();
    let dlg_cn = vm.current_dialogue_view(&db, &env).unwrap();

    // 第 1 次写盘 + 第 2 次覆写（生成 .bak）
    let snap = vm.create_snapshot(&repo, "2026-12-26 10:00:00".to_string());
    saves.save_slot(1, &snap, Some(&[0x89, b'P', b'N', b'G'])).unwrap();
    saves.save_slot(1, &snap, None).unwrap();
    assert!(saves.slot_path(1).with_extension("json.bak").exists());

    // 故意破坏主存档文件，验证自动回退 `.bak` 兜底恢复
    std::fs::write(saves.slot_path(1), b"{corrupted json").unwrap();
    let loaded = saves.load_slot(1).unwrap().expect("应通过 .bak 成功兜底恢复");

    // 切换为日文后读档，验证跨语种 100% 互通
    env.config.language = Language::JaJp;
    let mut vm2 = TorikoVm::new();
    vm2.restore_snapshot(&repo, &loaded).unwrap();
    let dlg_ja = vm2.current_dialogue_view(&db, &env).unwrap();
    assert_eq!(dlg_cn.txt_idx, dlg_ja.txt_idx);
    assert_ne!(dlg_cn.body, dlg_ja.body, "切语言读档后应呈现对应日文文本");

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

/// 6. 验证静态表与原盘全 CG 存档 `env.ini` 导入
#[test]
fn test_tables_and_original_env_ini_import() {
    let tables = GameTables::global();
    assert_eq!(tables.raw.tune_heroines.len(), 3);
    assert_eq!(tables.raw.cg_groups.len(), 99);
    let total_cgs: usize = tables.raw.cg_groups.iter().map(|g| g.cgs.len()).sum();
    assert_eq!(total_cgs, 581);
    assert_eq!(tables.raw.reco_scenes.len(), 67);
    assert_eq!(tables.raw.bgm_tracks.len(), 17);

    // 验证原盘附带的 `全CG存档\save\env.ini` 可无损导入
    let raw_env = PathBuf::from(r"U:\anti\yz\raw_games\虜ノ姫 ～淫魔の調律～\全CG存档\save\env.ini");
    if raw_env.exists() {
        let bytes = std::fs::read(&raw_env).unwrap();
        let mut env = GlobalEnv::default();
        let (cg_cnt, reco_cnt) = env.import_original_env_ini(&bytes).unwrap();
        assert_eq!(cg_cnt, 581);
        assert_eq!(reco_cnt, 67);
    }
}

/// 7. 验证 OP 阶段选人防重选死锁、零可选节点调律盘脱困返回及调律态存读档精确恢复
#[test]
fn test_tune_op_lock_deadlock_escape_and_snapshot_restore() {
    let pak = Arc::new(TnhPak::open(pak_path()).expect("打开资产包失败"));
    let repo = ScriptRepo::load_from_pak(&pak).expect("加载脚本仓库失败");
    let mut env = GlobalEnv::default();

    // 7.1 模拟 OP 阶段已完成希尔达 Chapter 0，并抵达第 2 次选人界面
    let mut vm = TorikoVm::new();
    vm.start_new_game(&repo).unwrap();
    vm.done_scripts.insert("02_ヒルダ_調教_01".to_string());
    vm.load_script(&repo, "05_共通_ＯＰキャラ選択前_02", 0).unwrap();
    let mut reached_heroine = false;
    for _ in 0..500 {
        let ws = vm.step_until_wait(&repo, &mut env, true).unwrap();
        match ws {
            VmWaitState::WaitingDialogue => vm.advance(),
            VmWaitState::WaitingTuneHeroine => {
                reached_heroine = true;
                break;
            }
            _ => vm.advance(),
        }
    }
    assert!(reached_heroine, "应抵达 OP 第 2 次选人界面");
    assert_eq!(vm.count_tune_available(0), 1, "莉迪亚 OP 节点应可选");
    assert_eq!(vm.count_tune_available(1), 0, "希尔达已完成 OP 节点，不应再可选");
    assert_eq!(vm.count_tune_available(2), 1, "艾蕾诺亚 OP 节点应可选");

    // 严禁重复选入无可选节点的希尔达
    assert!(
        vm.select_tune_heroine(1).is_err(),
        "OP 已完成的女主必须禁止再次选入防死锁"
    );

    // 7.2 在 WaitingTuneHeroine 状态下存读档，必须精确恢复 WaitingTuneHeroine 而非旧对白
    let snap_heroine = vm.create_snapshot(&repo, "2026-12-26 12:15:00".to_string());
    let mut vm_restored_h = TorikoVm::new();
    vm_restored_h.restore_snapshot(&repo, &snap_heroine).unwrap();
    assert_eq!(
        vm_restored_h.wait_state,
        VmWaitState::WaitingTuneHeroine,
        "选人界面读档应精确恢复 WaitingTuneHeroine"
    );

    // 7.3 模拟旧档卡在希尔达 0 可选节点的 WaitingTuneNode，校验一键脱困返回并续跑其他女主
    let mut vm_stuck = TorikoVm::new();
    vm_stuck.vars[11] = 0;
    vm_stuck.vars[12] = 0;
    vm_stuck.vars[13] = 0;
    vm_stuck.vars[14] = 0;
    vm_stuck.vars[15] = 1;
    vm_stuck.vars[18] = 19;
    vm_stuck.done_scripts.insert("02_ヒルダ_調教_01".to_string());
    vm_stuck.script_name = "02_ヒルダ_ＯＰ選択_01".to_string();
    vm_stuck.wait_state = VmWaitState::WaitingTuneNode { heroine_id: 1 };
    assert_eq!(vm_stuck.count_tune_available(1), 0);

    // 调律盘状态下存读档也能精确恢复 WaitingTuneNode { heroine_id: 1 }
    let snap_node = vm_stuck.create_snapshot(&repo, "2026-12-26 12:16:00".to_string());
    let mut vm_restored_n = TorikoVm::new();
    vm_restored_n.restore_snapshot(&repo, &snap_node).unwrap();
    assert_eq!(
        vm_restored_n.wait_state,
        VmWaitState::WaitingTuneNode { heroine_id: 1 }
    );

    // 从死锁调律盘脱困返回选人界面后，改选莉迪亚(0)并顺畅推进至莉迪亚调教盘
    vm_restored_n.return_to_tune_heroine(&repo).unwrap();
    assert_eq!(vm_restored_n.wait_state, VmWaitState::WaitingTuneHeroine);
    vm_restored_n.select_tune_heroine(0).unwrap();
    let mut reached_lydia_board = false;
    for _ in 0..800 {
        let ws = vm_restored_n.step_until_wait(&repo, &mut env, true).unwrap();
        match ws {
            VmWaitState::WaitingTuneNode { heroine_id: 0 } => {
                reached_lydia_board = true;
                break;
            }
            VmWaitState::WaitingDialogue | VmWaitState::WaitingTimer { .. } => {
                vm_restored_n.advance();
            }
            _ => vm_restored_n.advance(),
        }
    }
    assert!(reached_lydia_board, "脱困改选莉迪亚后应顺利进入莉迪亚调律盘");
    assert_eq!(vm_restored_n.count_tune_available(0), 1);

    // 验证调律点数下限钳制 >= 0
    vm_restored_n.vars[18] = 0;
    vm_restored_n.select_tune_node(&repo, 0).unwrap();
    assert_eq!(vm_restored_n.vars[18], 0, "剩余调律点数不得扣减为负数");
}
