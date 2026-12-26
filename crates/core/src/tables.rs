//! 原盘静态数据表模块（3×12 调律盘、99 组/581 张 CG、67 场 H 回想、17 首 BGM、TBLSTR 精确偏移表）
//!
//! 全部数据源自 Phase 1 对 `GAME_SYS.EXE` 与 `TBLSTR.ARC` 的精确静态提取，编译期内嵌零外部依赖。

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

const GAME_TABLES_JSON: &str = include_str!("../data/game_tables.json");
const TBLSTR_OFF_MAP_BIN: &[u8] = include_bytes!("../data/tblstr_off_map.bin");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TuneNode {
    pub idx: usize,
    pub row: usize,
    pub col: usize,
    pub aps: String,
    pub x: i32,
    pub y: i32,
    pub req_level: i32,
    pub scr: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TuneHeroine {
    pub id: usize,
    pub name_jp: String,
    pub name_cn: String,
    pub bg_parts: String,
    pub nodes: Vec<TuneNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CgEntry {
    pub env_idx: usize,
    pub cg_file: String,
    pub id_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CgGroup {
    pub group_idx: usize,
    pub tab: usize,
    pub raw_tab: usize,
    pub slot: usize,
    pub thumb_parts: String,
    pub cgs: Vec<CgEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoScene {
    pub idx: usize,
    pub tab: usize,
    pub thumb_parts: String,
    pub flag: u32,
    pub scr: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BgmTrack {
    pub idx: usize,
    pub file: String,
    pub title_jp: String,
    pub title_cn: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawGameTables {
    pub tune_heroines: Vec<TuneHeroine>,
    pub cg_groups: Vec<CgGroup>,
    pub reco_scenes: Vec<RecoScene>,
    pub bgm_tracks: Vec<BgmTrack>,
}

/// `TBLSTR.ARC` 字节偏移到 `(ari_idx, sub_idx, flag)` 的精确索引
#[derive(Debug, Clone, Copy)]
pub struct TblOffsetRef {
    pub ari_idx: u16,
    pub sub_idx: u8,
    pub flag: u8,
}

pub struct GameTables {
    pub raw: RawGameTables,
    /// `cg_file` (小写或去扩展名) -> `env_idx (0..581)`
    pub cg_name_to_env_idx: HashMap<String, usize>,
    /// 脚本名 (去 `.scr`) -> `reco_idx (0..67)`
    pub scr_to_reco_idx: HashMap<String, usize>,
    /// `TBLSTR.ARC` 原始字节偏移 -> `(ari_idx, sub_idx, flag)`
    pub tblstr_off_map: HashMap<u32, TblOffsetRef>,
}

static GLOBAL_TABLES: OnceLock<GameTables> = OnceLock::new();

impl GameTables {
    pub fn global() -> &'static Self {
        GLOBAL_TABLES.get_or_init(|| {
            let raw: RawGameTables =
                serde_json::from_str(GAME_TABLES_JSON).expect("内嵌 game_tables.json 解析失败");

            let mut cg_name_to_env_idx = HashMap::with_capacity(raw.cg_groups.len() * 8);
            for grp in &raw.cg_groups {
                for cg in &grp.cgs {
                    let full = cg.cg_file.to_ascii_lowercase();
                    let stem = full.trim_end_matches(".cg_").to_string();
                    cg_name_to_env_idx.insert(full, cg.env_idx);
                    cg_name_to_env_idx.insert(stem, cg.env_idx);
                }
            }

            let mut scr_to_reco_idx = HashMap::with_capacity(raw.reco_scenes.len() * 2);
            for r in &raw.reco_scenes {
                let stem = r.scr.trim_end_matches(".scr").to_string();
                scr_to_reco_idx.insert(stem.to_ascii_lowercase(), r.idx);
                scr_to_reco_idx.insert(r.scr.to_ascii_lowercase(), r.idx);
            }

            let rec_cnt = TBLSTR_OFF_MAP_BIN.len() / 8;
            let mut tblstr_off_map = HashMap::with_capacity(rec_cnt);
            for chunk in TBLSTR_OFF_MAP_BIN.chunks_exact(8) {
                let arc_off = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                let ari_idx = u16::from_le_bytes([chunk[4], chunk[5]]);
                let sub_idx = chunk[6];
                let flag = chunk[7];
                tblstr_off_map.insert(
                    arc_off,
                    TblOffsetRef {
                        ari_idx,
                        sub_idx,
                        flag,
                    },
                );
            }

            Self {
                raw,
                cg_name_to_env_idx,
                scr_to_reco_idx,
                tblstr_off_map,
            }
        })
    }

    pub fn find_cg_env_idx(&self, name: &str) -> Option<usize> {
        let low = name.trim().to_ascii_lowercase();
        let stem = low.trim_end_matches(".cg_");
        self.cg_name_to_env_idx
            .get(&low)
            .or_else(|| self.cg_name_to_env_idx.get(stem))
            .copied()
    }

    pub fn find_reco_idx(&self, scr_name: &str) -> Option<usize> {
        let low = scr_name.trim().to_ascii_lowercase();
        let stem = low.trim_end_matches(".scr");
        self.scr_to_reco_idx
            .get(&low)
            .or_else(|| self.scr_to_reco_idx.get(stem))
            .copied()
    }
}
