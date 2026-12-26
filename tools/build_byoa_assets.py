#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
《虜ノ姫 ～淫魔の調律～》iOS 移植离线多线程 BYOA 资产构建流水线 (Batch 2A)

功能：
1. 绝对只读解析原盘 11 对 .ARI/.ARC 与沙箱导出的汉化 VFS_TBLSTR.{ARI,ARC}
2. 多进程并行解码 Yane LZSS / BMP / AP (32bpp BGRA 自底向上) / APS 多态图集：
   - BG_ (231)：前 20 张灰度遮罩转 8-bit 灰度无损 PNG；余 211 张转高质量 WebP (q=92)
   - CG_ (581) + CGW (581)：CG_ 转 WebP (q=92)；逐对计算 Tight-BBox 差异，仅存 518 张局部 WebP (q=95) 补丁
   - SP_ (179)：Tight-Trim 透明裁切存无损透明 WebP + 精确偏移元数据表
   - PARTS (230)：保持原图集坐标不裁剪存无损 WebP + 120 个 APS 完整帧元数据表
3. 零损直装 190 份 SCR 脚本与 7,588 首明文 Ogg Vorbis (BGM/VO1/VO2/WAV)
4. 清洗并严格 1:1 对齐 19,623 主条目 / 31,613 双语文本记录（清除中文等长补齐尾空格）
5. 基于 Noto Sans SC Medium 生成中日合集子集字体（0 缺字）
6. 封装为单文件零拷贝只读包 toriko.tnhpak (TNHPAK01 v1, 8字节对齐 + 逐条 CRC32)
7. 使用 ffmpeg 转码 Toriko_OP800_M.mpg 为 800x600@30fps Theora/Vorbis toriko_op.ogv
"""

from __future__ import annotations

import argparse
import ctypes
import io
import json
import os
import struct
import subprocess
import sys
import time
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Any

import numpy as np
from fontTools.subset import Options as SubsetOptions
from fontTools.subset import Subsetter
from fontTools.ttLib import TTFont
from PIL import Image

# ============================================================================
# 路径与常量定义
# ============================================================================
RAW_DIR = Path(r"U:\anti\yz\raw_games\虜ノ姫 ～淫魔の調律～")
VFS_DIR = Path(r"U:\anti\yz\temp\torikonohime_probe\gpt_vfs")
PROJ_DIR = Path(__file__).resolve().parent.parent
OUT_DIR = PROJ_DIR / "assets_out"

DEFAULT_FONT_CANDIDATES = [
    Path(r"C:\Windows\Fonts\Noto Sans SC Medium (TrueType).otf"),
    Path(r"C:\Windows\Fonts\Noto Sans SC (TrueType).otf"),
]

TNHPAK_MAGIC = b"TNHPAK01"
TNHPAK_VERSION = 1

KIND_RAW = 0
KIND_WEBP = 1
KIND_MASK_PNG = 2
KIND_OGG = 3
KIND_JSON = 4
KIND_FONT = 5

FLAG_LOSSLESS = 0x01
FLAG_HAS_ALPHA = 0x02
FLAG_TRIMMED = 0x04

# 5 角色 SP_ 面部差分贴合坐标（GAME_SYS.EXE 0x4c8530..0x4cc000 反汇编实证）
SP_FACE_COORDS: dict[str, dict[str, Any]] = {
    "リディア": {"x": 376, "y": 104, "w": 106, "h": 95, "bases": ["リディア0000.sp_", "リディアa000.sp_"]},
    "ヒルダ": {"x": 346, "y": 103, "w": 110, "h": 96, "bases": ["ヒルダ0000.sp_", "ヒルダa000.sp_"]},
    "エレノア": {"x": 348, "y": 93, "w": 95, "h": 94, "bases": ["エレノア0000.sp_", "エレノアa000.sp_"]},
    "ノーラ": {"x": 362, "y": 88, "w": 113, "h": 107, "bases": ["ノーラ0000.sp_", "ノーラa000.sp_"]},
    "エリオット": {"x": 350, "y": 147, "w": 103, "h": 90, "bases": ["エリオット0000.sp_"]},
}

# BG_ 前 20 张（idx 0..19）为 800x600 灰度转场遮罩
MASK_BG_COUNT = 20

# UI 静态双语文案白名单字符（防子集字体缺 UI 字）
UI_STATIC_EXTRA_TEXT = (
    "简体中文日本語切换语言开始游戏继续游戏从头开始CG鉴赏事件回想音乐鉴赏退出游戏"
    "存档读档快速存档快速读档返回上一选项返回标题返回回想全屏窗口快进自动播放语音重播"
    "系统设置帮助关闭隐藏界面履历记录对话历史声音与特效消息控制音量调节主音量背景音乐"
    "音效循环音效角色语音总开关翻页不切断语音丽迪雅莉迪亚希尔达艾蕾诺亚埃莉诺诺拉"
    "其他男性其他女性特效开关淡入淡出遮罩转场按键跳过特效未读强制快进过选项维持快进"
    "调律盘维持快进语音无限循环自动播放等待语音播完自动速度文字速度静音解锁全部CG与回想"
    "确认取消是返回上一页下一页第页共槽空存档位保存成功读取成功已覆盖旧存档确定要"
    "退出到标题画面吗退出游戏吗读取此存档吗覆盖此存档吗消耗1点调律点数开始调教吗"
    "剩余调律点数阶段条件前置未达成已完成未解锁已解锁总完成度单曲循环停止播放暂停"
    "正在播放双指轻点隐藏界面上滑查看履历单指轻点切换差分双指捏合缩放画面"
    "開始続きから鑑賞回想音楽終了設定履歴音量文字速度自動再生早送り音声再生"
    "セーブロードクイックセーブクイックロード前の選択肢に戻るタイトルへ戻る"
    "リディアヒルダエレノアノーラエリオットクロード調律ポイント残数確認はいキャンセルいいえ"
    "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
    "年月日時分秒曜日日月火水木金土上午下午星期"
    "！＂＃＄％＆＇（）＊＋，－．／：；＜＝＞？＠［＼］＾＿｀｛｜｝～"
    "、。・…―—「」『』【】（）〔〕《》〈〉？！：；～〜♪♥♡★☆●○◆◇■□▲△▼▽←→↑↓×÷±"
)


# ============================================================================
# 基础二进制解析工具（Yane WFL1 / LZSS / AP / APS / TBLSTR）
# ============================================================================
_NATIVE_LZSS_FN = None


def _get_native_lzss():
    global _NATIVE_LZSS_FN
    if _NATIVE_LZSS_FN is not None:
        return _NATIVE_LZSS_FN
    dll_path = PROJ_DIR / "target" / "release" / "gal_core.dll"
    if dll_path.exists():
        lib = ctypes.CDLL(str(dll_path))
        fn = lib.yane_lzss_decompress
        fn.argtypes = [ctypes.c_char_p, ctypes.c_size_t, ctypes.c_char_p, ctypes.c_size_t]
        fn.restype = ctypes.c_size_t
        _NATIVE_LZSS_FN = fn
        return fn
    _NATIVE_LZSS_FN = False
    return False


def lzss_decompress(comp: bytes, unp: int) -> bytes:
    """Yane MSB-first 1-bit LZSS 解压（优先走原生 Rust gal_core.dll，比纯 Python 快 ~150x）"""
    fn = _get_native_lzss()
    if fn:
        out_buf = ctypes.create_string_buffer(unp)
        written = fn(comp, len(comp), out_buf, unp)
        return out_buf.raw[:written]
    # 兜底纯 Python 实现
    out = bytearray(unp)
    ring = bytearray(4096)
    rpos = 1
    opos = 0
    pos = 0
    n = len(comp)
    buf = 0
    bits = 0
    while opos < unp:
        if bits == 0:
            if pos >= n:
                break
            buf = comp[pos]
            pos += 1
            bits = 8
        bits -= 1
        if (buf >> bits) & 1:
            if bits == 8:
                b = buf
                bits = 0
            elif bits == 0:
                if pos >= n:
                    break
                b = comp[pos]
                pos += 1
            else:
                if pos >= n:
                    break
                nb = comp[pos]
                pos += 1
                b = ((buf & ((1 << bits) - 1)) << (8 - bits)) | (nb >> bits)
                buf = nb
            out[opos] = b
            opos += 1
            ring[rpos] = b
            rpos = (rpos + 1) & 0xFFF
        else:
            need = 12
            off = 0
            while need > 0:
                if bits == 0:
                    if pos >= n:
                        break
                    buf = comp[pos]
                    pos += 1
                    bits = 8
                take = need if need < bits else bits
                bits -= take
                off = (off << take) | ((buf >> bits) & ((1 << take) - 1))
                need -= take
            if off == 0:
                break
            need = 4
            lval = 0
            while need > 0:
                if bits == 0:
                    if pos >= n:
                        break
                    buf = comp[pos]
                    pos += 1
                    bits = 8
                take = need if need < bits else bits
                bits -= take
                lval = (lval << take) | ((buf >> bits) & ((1 << take) - 1))
                need -= take
            length = lval + 2
            if opos + length > unp:
                length = unp - opos
            for _ in range(length):
                b = ring[off]
                off = (off + 1) & 0xFFF
                out[opos] = b
                opos += 1
                ring[rpos] = b
                rpos = (rpos + 1) & 0xFFF
    return bytes(out[:opos])


def iter_wfl1(raw_dir: Path, stem: str) -> list[tuple[str, int, int, int]]:
    """解析 WFL1 .ARI 索引，返回 [(name_utf8, flags, comp_size, data_offset), ...]"""
    ari = (raw_dir / f"{stem}.ARI").read_bytes()
    arc_size = (raw_dir / f"{stem}.ARC").stat().st_size
    pos = 0
    arc_pos = 4
    entries: list[tuple[str, int, int, int]] = []
    while pos < len(ari):
        nlen = struct.unpack_from("<I", ari, pos)[0]
        rname = ari[pos + 4 : pos + 4 + nlen]
        fl, sz = struct.unpack_from("<HI", ari, pos + 4 + nlen)
        pos += 4 + nlen + 6
        doff = arc_pos + 4 + nlen + 6
        extra = 4 if fl == 1 else 0
        name = bytes(b ^ 0xFF for b in rname).decode("cp932")
        entries.append((name, fl, sz, doff))
        arc_pos = doff + extra + sz
    if arc_pos != arc_size:
        raise ValueError(f"{stem}.ARC 字节未闭合: parsed={arc_pos} != actual={arc_size}")
    return entries


def read_wfl1_entry(f, fl: int, sz: int, doff: int) -> bytes:
    """从已打开的 WFL1 .ARC 文件读取并按需 LZSS 解压单条目"""
    f.seek(doff)
    if fl == 1:
        unp = struct.unpack("<I", f.read(4))[0]
        raw = lzss_decompress(f.read(sz), unp)
        if len(raw) != unp:
            raise ValueError(f"LZSS 解压长度不匹配: got={len(raw)} != expected={unp}")
        return raw
    return f.read(sz)


def decode_ap_image(data: bytes) -> Image.Image:
    """解码私有 AP 32bpp BGRA 自底向上图像为 RGBA PIL Image"""
    if data[:2] != b"AP":
        raise ValueError(f"非 AP 图像头: {data[:4]!r}")
    w, h, _bpp_field = struct.unpack_from("<IIH", data, 2)
    pix = data[12:]
    if len(pix) != w * h * 4:
        raise ValueError(f"AP 像素字节长度不匹配: {len(pix)} != {w}*{h}*4")
    return Image.frombytes("RGBA", (w, h), pix, "raw", "BGRA", 0, -1)


def parse_aps_exact(raw: bytes) -> tuple[dict[str, Any], bytes]:
    """完整解析 PARTS.ARC 中的 APS 动画/多态按钮容器"""
    p = 0
    num_src = struct.unpack_from("<H", raw, p)[0]
    p += 2
    src_paths: list[str] = []
    for _ in range(num_src):
        pl = struct.unpack_from("<I", raw, p)[0]
        p += 4
        src_paths.append(raw[p : p + pl].decode("cp932", errors="replace"))
        p += pl
    num_pat = struct.unpack_from("<H", raw, p)[0]
    p += 2
    patterns: list[dict[str, Any]] = []
    for _ in range(num_pat):
        nl = struct.unpack_from("<I", raw, p)[0]
        p += 4
        pname = raw[p : p + nl].decode("cp932", errors="replace")
        p += nl
        loop_flag, seq_len = struct.unpack_from("<HH", raw, p)
        p += 4
        seq = list(struct.unpack_from(f"<{seq_len}i", raw, p))
        p += 4 * seq_len
        cells: list[list[int]] = []
        for _ in range(seq_len):
            cells.append(list(struct.unpack_from("<7i", raw, p)))
            p += 28
        patterns.append({
            "name": pname,
            "loop": loop_flag,
            "seq": seq,
            "cells": cells,
        })
    img_flag, img_sz = struct.unpack_from("<HI", raw, p)
    if img_flag == 1:
        unp = struct.unpack_from("<I", raw, p + 6)[0]
        if p + 10 + img_sz != len(raw):
            raise ValueError(f"APS 压缩体长度不闭合: {p + 10 + img_sz} != {len(raw)}")
        img_bytes = lzss_decompress(raw[p + 10 : p + 10 + img_sz], unp)
    else:
        if p + 6 + img_sz != len(raw):
            raise ValueError(f"APS 非压缩体长度不闭合: {p + 6 + img_sz} != {len(raw)}")
        img_bytes = raw[p + 6 : p + 6 + img_sz]
    meta = {
        "num_src": num_src,
        "patterns": patterns,
    }
    return meta, img_bytes


def encode_webp_bytes(img: Image.Image, *, quality: int, lossless: bool, method: int = 4) -> bytes:
    buf = io.BytesIO()
    img.save(buf, format="WEBP", quality=quality, lossless=lossless, method=method)
    return buf.getvalue()


def encode_gray_png_bytes(img: Image.Image) -> bytes:
    gray = img.convert("L")
    buf = io.BytesIO()
    gray.save(buf, format="PNG", optimize=True)
    return buf.getvalue()


# ============================================================================
# 多进程 Worker 任务函数（顶层函数便于 Windows spawn pickle）
# ============================================================================
def _worker_bg_chunk(args: tuple[str, list[tuple[int, str, int, int, int]]]) -> list[dict[str, Any]]:
    arc_path, chunk = args
    results: list[dict[str, Any]] = []
    with open(arc_path, "rb") as f:
        for idx, name, fl, sz, doff in chunk:
            raw_bmp = read_wfl1_entry(f, fl, sz, doff)
            img = Image.open(io.BytesIO(raw_bmp))
            img.load()
            w, h = img.size
            is_mask = idx < MASK_BG_COUNT
            is_scroll = h > 600
            if is_mask:
                payload = encode_gray_png_bytes(img)
                kind = KIND_MASK_PNG
                flags = FLAG_LOSSLESS
            else:
                if img.mode != "RGB":
                    img = img.convert("RGB")
                payload = encode_webp_bytes(img, quality=92, lossless=False, method=4)
                kind = KIND_WEBP
                flags = 0
            results.append({
                "key": f"bg/{name}",
                "name": name,
                "idx": idx,
                "kind": kind,
                "flags": flags,
                "orig_w": w,
                "orig_h": h,
                "is_mask": is_mask,
                "is_scroll": is_scroll,
                "payload": payload,
                "crc32": zlib.crc32(payload) & 0xFFFFFFFF,
            })
    return results


def _worker_cg_pair_chunk(
    args: tuple[str, str, list[tuple[int, str, int, int, int, str, int, int, int]]]
) -> list[dict[str, Any]]:
    cg_arc_path, cgw_arc_path, chunk = args
    results: list[dict[str, Any]] = []
    with open(cg_arc_path, "rb") as f_cg, open(cgw_arc_path, "rb") as f_cgw:
        for idx, cg_name, cg_fl, cg_sz, cg_off, cgw_name, cgw_fl, cgw_sz, cgw_off in chunk:
            raw_cg = read_wfl1_entry(f_cg, cg_fl, cg_sz, cg_off)
            raw_cgw = read_wfl1_entry(f_cgw, cgw_fl, cgw_sz, cgw_off)

            cg_img = Image.open(io.BytesIO(raw_cg)).convert("RGB")
            cgw_img = Image.open(io.BytesIO(raw_cgw)).convert("RGB")
            w, h = cg_img.size
            if cgw_img.size != (w, h):
                raise ValueError(f"CG 与 CGW 尺寸不匹配: {cg_name} {cg_img.size} vs {cgw_name} {cgw_img.size}")

            cg_payload = encode_webp_bytes(cg_img, quality=92, lossless=False, method=4)
            cg_crc = zlib.crc32(cg_payload) & 0xFFFFFFFF

            cg_arr = np.asarray(cg_img)
            cgw_arr = np.asarray(cgw_img)
            diff_mask = np.any(cg_arr != cgw_arr, axis=2)

            if not np.any(diff_mask):
                patch_info = {
                    "cgw_name": cgw_name,
                    "identical": True,
                    "patch_key": None,
                    "x": 0,
                    "y": 0,
                    "w": 0,
                    "h": 0,
                    "orig_w": w,
                    "orig_h": h,
                    "diff_ratio": 0.0,
                }
                patch_entry = None
            else:
                ys, xs = np.where(diff_mask)
                x0 = int(xs.min())
                y0 = int(ys.min())
                x1 = int(xs.max()) + 1
                y1 = int(ys.max()) + 1
                pw = x1 - x0
                ph = y1 - y0
                patch_img = cgw_img.crop((x0, y0, x1, y1))
                # 局部补丁面积均值仅 7.25%，使用 q=95 消除边缘色差同时维持极小体积
                patch_payload = encode_webp_bytes(patch_img, quality=95, lossless=False, method=4)
                patch_key = f"cgw_patch/{cg_name}"
                patch_info = {
                    "cgw_name": cgw_name,
                    "identical": False,
                    "patch_key": patch_key,
                    "x": x0,
                    "y": y0,
                    "w": pw,
                    "h": ph,
                    "orig_w": w,
                    "orig_h": h,
                    "diff_ratio": round(float(pw * ph) / float(w * h), 6),
                }
                patch_entry = {
                    "key": patch_key,
                    "kind": KIND_WEBP,
                    "flags": 0,
                    "orig_w": pw,
                    "orig_h": ph,
                    "payload": patch_payload,
                    "crc32": zlib.crc32(patch_payload) & 0xFFFFFFFF,
                }

            results.append({
                "idx": idx,
                "cg_name": cg_name,
                "cg_entry": {
                    "key": f"cg/{cg_name}",
                    "kind": KIND_WEBP,
                    "flags": 0,
                    "orig_w": w,
                    "orig_h": h,
                    "payload": cg_payload,
                    "crc32": cg_crc,
                },
                "patch_info": patch_info,
                "patch_entry": patch_entry,
            })
    return results


def _worker_sp_chunk(args: tuple[str, list[tuple[int, str, int, int, int]]]) -> list[dict[str, Any]]:
    arc_path, chunk = args
    results: list[dict[str, Any]] = []
    with open(arc_path, "rb") as f:
        for idx, name, fl, sz, doff in chunk:
            raw_ap = read_wfl1_entry(f, fl, sz, doff)
            img = decode_ap_image(raw_ap)
            orig_w, orig_h = img.size
            bbox = img.getbbox()
            if bbox is None:
                x0, y0, x1, y1 = 0, 0, 1, 1
            else:
                x0, y0, x1, y1 = bbox
            trimmed = img.crop((x0, y0, x1, y1))
            tw, th = trimmed.size
            is_trimmed = (x0 != 0 or y0 != 0 or tw != orig_w or th != orig_h)
            payload = encode_webp_bytes(trimmed, quality=80, lossless=True, method=4)
            flags = FLAG_LOSSLESS | FLAG_HAS_ALPHA | (FLAG_TRIMMED if is_trimmed else 0)
            results.append({
                "key": f"sp/{name}",
                "name": name,
                "idx": idx,
                "kind": KIND_WEBP,
                "flags": flags,
                "orig_w": orig_w,
                "orig_h": orig_h,
                "trim_x": x0,
                "trim_y": y0,
                "trim_w": tw,
                "trim_h": th,
                "payload": payload,
                "crc32": zlib.crc32(payload) & 0xFFFFFFFF,
            })
    return results


def _worker_parts_chunk(args: tuple[str, list[tuple[int, str, int, int, int]]]) -> list[dict[str, Any]]:
    arc_path, chunk = args
    results: list[dict[str, Any]] = []
    with open(arc_path, "rb") as f:
        for idx, name, fl, sz, doff in chunk:
            raw = read_wfl1_entry(f, fl, sz, doff)
            aps_meta = None
            has_alpha = False
            if raw[:2] == b"BM":
                img = Image.open(io.BytesIO(raw)).convert("RGB")
                src_fmt = "BMP"
            elif raw[:2] == b"AP":
                img = decode_ap_image(raw)
                has_alpha = True
                src_fmt = "AP"
            else:
                aps_meta, inner = parse_aps_exact(raw)
                if inner[:2] == b"AP":
                    img = decode_ap_image(inner)
                    has_alpha = True
                    src_fmt = "APS_AP"
                elif inner[:2] == b"BM":
                    img = Image.open(io.BytesIO(inner)).convert("RGB")
                    src_fmt = "APS_BMP"
                else:
                    raise ValueError(f"PARTS 未知内嵌图像格式 {name}: {inner[:4]!r}")

            w, h = img.size
            # UI 部件与 APS 图集严禁裁剪，使用无损 WebP 保留像素级锐利度与帧坐标
            payload = encode_webp_bytes(img, quality=80, lossless=True, method=4)
            flags = FLAG_LOSSLESS | (FLAG_HAS_ALPHA if has_alpha else 0)
            results.append({
                "key": f"parts/{name}",
                "name": name,
                "idx": idx,
                "kind": KIND_WEBP,
                "flags": flags,
                "orig_w": w,
                "orig_h": h,
                "src_fmt": src_fmt,
                "has_alpha": has_alpha,
                "aps": aps_meta,
                "payload": payload,
                "crc32": zlib.crc32(payload) & 0xFFFFFFFF,
            })
    return results


# ============================================================================
# 双语文本清洗对齐与字体子集化
# ============================================================================
def parse_tblstr_file(ari_path: Path, arc_path: Path, encoding: str) -> list[list[tuple[int, str]]]:
    ari_b = ari_path.read_bytes()
    arc_b = arc_path.read_bytes()
    cnt = struct.unpack_from("<I", ari_b, 0)[0]
    offs = [4] + list(struct.unpack_from(f"<{cnt - 1}I", ari_b, 4))
    entries: list[list[tuple[int, str]]] = []
    for i in range(cnt):
        p = offs[i]
        nxt = offs[i + 1] if i + 1 < cnt else len(arc_b)
        subs: list[tuple[int, str]] = []
        while p < nxt:
            fl, sl = struct.unpack_from("<II", arc_b, p)
            raw = arc_b[p + 8 : p + 8 + sl]
            nu = raw.find(b"\x00")
            enc = bytes(b ^ 0xFF for b in (raw[:nu] if nu != -1 else raw))
            txt = enc.decode(encoding)
            subs.append((fl, txt))
            p += 8 + sl
        if p != nxt:
            raise ValueError(f"TBLSTR 条目 {i} 边界不闭合: {p} != {nxt}")
        entries.append(subs)
    return entries


def build_bilingual_pack() -> tuple[dict[str, Any], set[str]]:
    jp_entries = parse_tblstr_file(RAW_DIR / "TBLSTR.ARI", RAW_DIR / "TBLSTR.ARC", "cp932")
    cn_entries = parse_tblstr_file(VFS_DIR / "VFS_TBLSTR.ARI", VFS_DIR / "VFS_TBLSTR.ARC", "gb18030")

    if len(jp_entries) != 19_623 or len(cn_entries) != 19_623:
        raise ValueError(f"TBLSTR 主条目数异常: JP={len(jp_entries)}, CN={len(cn_entries)}")

    out_entries: list[dict[str, Any]] = []
    sub_count = 0
    translated_count = 0
    union_chars: set[str] = set()

    for idx, (j_subs, c_subs) in enumerate(zip(jp_entries, cn_entries)):
        if len(j_subs) != len(c_subs):
            raise ValueError(f"条目 {idx} 子记录数不匹配: JP={len(j_subs)} vs CN={len(c_subs)}")
        subs_out: list[dict[str, Any]] = []
        for (jf, jt), (cf, ct) in zip(j_subs, c_subs):
            if jf != cf:
                raise ValueError(f"条目 {idx} flag 不匹配: JP={jf} vs CN={cf}")
            # 清除汉化版等长覆写引入的尾随 ASCII 空格
            ct_clean = ct.rstrip(" ") if not jt.endswith(" ") else ct
            # 严格校验清洗门禁
            if "\\n" in jt or "\\n" in ct_clean:
                raise ValueError(f"发现字面量 \\n: idx={idx}")
            for ch in jt + ct_clean:
                if ord(ch) < 0x20 and ch != "\n":
                    raise ValueError(f"发现非法控制符 U+{ord(ch):04X}: idx={idx}")
                if ord(ch) >= 0x20:
                    union_chars.add(ch)
            if jt.strip() and not ct_clean.strip():
                raise ValueError(f"发现空译文: idx={idx}, jp={jt!r}")
            if jt != ct_clean:
                translated_count += 1
            sub_count += 1
            subs_out.append({"flag": jf, "jp": jt, "cn": ct_clean})
        out_entries.append({"ari_idx": idx, "subs": subs_out})

    if sub_count != 31_613:
        raise ValueError(f"TBLSTR 子记录总数异常: {sub_count} != 31613")

    pack = {
        "schema_version": 1,
        "entry_count": len(out_entries),
        "sub_count": sub_count,
        "translated_count": translated_count,
        "unique_story_chars": len(union_chars),
        "entries": out_entries,
    }
    return pack, union_chars


def build_subset_font(story_chars: set[str], out_dir: Path) -> tuple[Path, bytes, dict[str, Any]]:
    src_font: Path | None = None
    for cand in DEFAULT_FONT_CANDIDATES:
        if cand.exists():
            src_font = cand
            break
    if src_font is None:
        raise FileNotFoundError("未找到 Noto Sans SC 开源字体")

    tt_src = TTFont(str(src_font))
    src_cmap = tt_src.getBestCmap()

    # 构建完整字符白名单：剧情 3,996 字并集 ∪ ASCII ∪ 全假名/标点 ∪ UI 双语文案 ∪ GB2312 常用汉字缓冲
    keep_cps: set[int] = set()
    for ch in story_chars:
        keep_cps.add(ord(ch))
    for ch in UI_STATIC_EXTRA_TEXT:
        keep_cps.add(ord(ch))
    # ASCII 可打印
    for cp in range(0x20, 0x7F):
        keep_cps.add(cp)
    # 日文标点、平假名、片假名、半角/全角符号
    for cp in range(0x3000, 0x3100):
        if cp in src_cmap:
            keep_cps.add(cp)
    for cp in range(0xFF01, 0xFF60):
        if cp in src_cmap:
            keep_cps.add(cp)
    # 追加 GB2312 一级常用汉字（约 3,755 字）作为常用字缓冲，防止动态文本/存档名偶发缺字
    for hi in range(0xB0, 0xD8):
        for lo in range(0xA1, 0xFF):
            if hi == 0xD7 and lo >= 0xFA:
                continue
            try:
                ch = bytes([hi, lo]).decode("gb2312")
                cp = ord(ch)
                if cp in src_cmap:
                    keep_cps.add(cp)
            except UnicodeDecodeError:
                pass

    # 校验剧情字符 0 缺字
    missing_story = [c for c in story_chars if ord(c) not in src_cmap]
    if missing_story:
        raise RuntimeError(f"源字体缺失 {len(missing_story)} 个剧情字符: {''.join(missing_story[:20])}")

    options = SubsetOptions()
    options.layout_features = ["kern", "liga", "ccmp", "locl", "palt"]
    options.name_IDs = ["*"]
    options.notdef_outline = True
    options.recalc_bounds = True
    options.recalc_timestamp = False
    options.desubroutinize = False

    subsetter = Subsetter(options=options)
    subsetter.populate(unicodes=sorted(keep_cps))
    subsetter.subset(tt_src)

    # 确定扩展名并导出
    is_cff = "CFF " in tt_src or "CFF2" in tt_src
    ext = "otf" if is_cff else "ttf"
    out_font_path = out_dir / f"toriko_cjk.{ext}"
    tt_src.save(str(out_font_path))

    # 读取固定行高度量并反向验证子集 0 缺字
    tt_check = TTFont(str(out_font_path))
    sub_cmap = tt_check.getBestCmap()
    missing_after = [c for c in story_chars if ord(c) not in sub_cmap]
    if missing_after:
        raise RuntimeError(f"子集字体缺失 {len(missing_after)} 个剧情字符")

    hhea = tt_check["hhea"]
    head = tt_check["head"]
    os2 = tt_check["OS/2"]
    font_bytes = out_font_path.read_bytes()
    font_meta = {
        "source_font": src_font.name,
        "output_filename": out_font_path.name,
        "format": ext,
        "size_bytes": len(font_bytes),
        "glyph_count": len(tt_check.getGlyphOrder()),
        "covered_codepoints": len(sub_cmap),
        "story_chars_count": len(story_chars),
        "story_chars_missing": 0,
        "units_per_em": int(head.unitsPerEm),
        "ascent": int(hhea.ascent),
        "descent": int(hhea.descent),
        "line_gap": int(hhea.lineGap),
        "typo_ascender": int(os2.sTypoAscender),
        "typo_descender": int(os2.sTypoDescender),
        "recommended_line_height_ratio": round(
            float(hhea.ascent - hhea.descent + hhea.lineGap) / float(head.unitsPerEm), 4
        ),
    }
    tt_check.close()
    tt_src.close()
    return out_font_path, font_bytes, font_meta


# ============================================================================
# .tnhpak v1 流式写入器
# ============================================================================
class TnhPakWriter:
    def __init__(self, out_path: Path):
        self.out_path = out_path
        self.tmp_path = out_path.with_suffix(".tnhpak.tmp")
        self.f = open(self.tmp_path, "wb")
        # 预留 32 字节头
        self.f.write(b"\x00" * 32)
        self.records: list[tuple[str, int, int, int, int, int, int, int]] = []
        self.seen_keys: set[str] = set()

    def add(
        self,
        key: str,
        kind: int,
        payload: bytes,
        *,
        flags: int = 0,
        orig_w: int = 0,
        orig_h: int = 0,
        crc32_val: int | None = None,
    ) -> None:
        if key in self.seen_keys:
            raise ValueError(f"重复的 pak 键名: {key}")
        self.seen_keys.add(key)

        # 8 字节对齐数据起点
        pos = self.f.tell()
        pad = (8 - (pos & 7)) & 7
        if pad:
            self.f.write(b"\x00" * pad)
            pos += pad

        self.f.write(payload)
        crc = crc32_val if crc32_val is not None else (zlib.crc32(payload) & 0xFFFFFFFF)
        self.records.append((key, kind, flags, pos, len(payload), crc, orig_w, orig_h))

    def finalize(self) -> int:
        # 8 字节对齐索引起点
        pos = self.f.tell()
        pad = (8 - (pos & 7)) & 7
        if pad:
            self.f.write(b"\x00" * pad)
            pos += pad

        index_offset = pos
        for key, kind, flags, offset, size, crc, ow, oh in self.records:
            kb = key.encode("utf-8")
            self.f.write(
                struct.pack(
                    "<BBHIQQIHH",
                    kind,
                    flags,
                    0,
                    len(kb),
                    offset,
                    size,
                    crc,
                    ow,
                    oh,
                )
            )
            self.f.write(kb)
        end_pos = self.f.tell()
        index_size = end_pos - index_offset

        # 回写 32 字节头
        self.f.seek(0)
        self.f.write(
            struct.pack(
                "<8sIIQQ",
                TNHPAK_MAGIC,
                TNHPAK_VERSION,
                len(self.records),
                index_offset,
                index_size,
            )
        )
        self.f.flush()
        os.fsync(self.f.fileno())
        self.f.close()
        os.replace(self.tmp_path, self.out_path)
        return end_pos


def chunk_list(items: list[Any], num_chunks: int) -> list[list[Any]]:
    if not items:
        return []
    k = max(1, min(num_chunks, len(items)))
    sz = (len(items) + k - 1) // k
    return [items[i : i + sz] for i in range(0, len(items), sz)]


def transcode_op_video(src_mpg: Path, dst_ogv: Path) -> dict[str, Any]:
    tmp_ogv = dst_ogv.with_suffix(".ogv.tmp")
    cmd = [
        "ffmpeg",
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        str(src_mpg),
        "-c:v",
        "libtheora",
        "-qscale:v",
        "7",
        "-r",
        "30",
        "-s",
        "800x600",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "libvorbis",
        "-qscale:a",
        "5",
        "-ar",
        "44100",
        "-ac",
        "2",
        "-f",
        "ogg",
        str(tmp_ogv),
    ]
    t0 = time.perf_counter()
    proc = subprocess.run(cmd, capture_output=True, text=True, timeout=180)
    if proc.returncode != 0:
        raise RuntimeError(f"ffmpeg 转码失败 (rc={proc.returncode}): {proc.stderr}")
    os.replace(tmp_ogv, dst_ogv)
    return {
        "src_bytes": src_mpg.stat().st_size,
        "dst_bytes": dst_ogv.stat().st_size,
        "elapsed_sec": round(time.perf_counter() - t0, 2),
    }


# ============================================================================
# 主构建流程
# ============================================================================
def main() -> int:
    try:
        sys.stdout.reconfigure(line_buffering=True)
    except Exception:
        pass
    parser = argparse.ArgumentParser(description="《虜ノ姫》离线多线程 BYOA 构建流水线")
    parser.add_argument("--workers", type=int, default=min(os.cpu_count() or 8, 12))
    parser.add_argument("--skip-video", action="store_true", help="若 toriko_op.ogv 已存在则跳过重转")
    args = parser.parse_args()

    t_start = time.perf_counter()
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    pak_path = OUT_DIR / "toriko.tnhpak"
    ogv_path = OUT_DIR / "toriko_op.ogv"

    lzss_mode = "Rust Native DLL" if _get_native_lzss() else "Pure Python Fallback"
    print(f"[build] 并发线程数: {args.workers} | LZSS 引擎: {lzss_mode} | 输出: {OUT_DIR}", flush=True)

    # 0. 读取所有 WFL1 索引
    bg_entries = iter_wfl1(RAW_DIR, "BG_")
    cg_entries = iter_wfl1(RAW_DIR, "CG_")
    cgw_entries = iter_wfl1(RAW_DIR, "CGW")
    sp_entries = iter_wfl1(RAW_DIR, "SP_")
    parts_entries = iter_wfl1(RAW_DIR, "PARTS")
    scr_entries = iter_wfl1(RAW_DIR, "SCR")
    bgm_entries = iter_wfl1(RAW_DIR, "BGM")
    vo1_entries = iter_wfl1(RAW_DIR, "VO1")
    vo2_entries = iter_wfl1(RAW_DIR, "VO2")
    wav_entries = iter_wfl1(RAW_DIR, "WAV")

    assert len(cg_entries) == len(cgw_entries) == 581, "CG_ 与 CGW 条目数必须为 581"

    stats: dict[str, dict[str, Any]] = {}
    writer = TnhPakWriter(pak_path)

    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        # 1. BG_ (231)
        t0 = time.perf_counter()
        bg_tasks = [(str(RAW_DIR / "BG_.ARC"), ch) for ch in chunk_list([(i, *e) for i, e in enumerate(bg_entries)], args.workers)]
        bg_meta: dict[str, Any] = {}
        bg_bytes_total = 0
        mask_bytes_total = 0
        for batch in pool.map(_worker_bg_chunk, bg_tasks):
            for item in batch:
                writer.add(
                    item["key"],
                    item["kind"],
                    item["payload"],
                    flags=item["flags"],
                    orig_w=item["orig_w"],
                    orig_h=item["orig_h"],
                    crc32_val=item["crc32"],
                )
                if item["is_mask"]:
                    mask_bytes_total += len(item["payload"])
                else:
                    bg_bytes_total += len(item["payload"])
                bg_meta[item["name"]] = {
                    "idx": item["idx"],
                    "key": item["key"],
                    "w": item["orig_w"],
                    "h": item["orig_h"],
                    "is_mask": item["is_mask"],
                    "is_scroll": item["is_scroll"],
                }
        stats["BG_"] = {
            "count": len(bg_entries),
            "mask_count": MASK_BG_COUNT,
            "bg_webp_bytes": bg_bytes_total,
            "mask_png_bytes": mask_bytes_total,
            "elapsed_sec": round(time.perf_counter() - t0, 2),
        }
        print(
            f"[build] BG_ 完成: {len(bg_entries)} 张 (遮罩无损PNG={mask_bytes_total/1048576:.2f} MiB, "
            f"背景WebP={bg_bytes_total/1048576:.2f} MiB, {stats['BG_']['elapsed_sec']}s)"
        )

        # 2. CG_ (581) + CGW (518 Tight-BBox 差异补丁)
        t0 = time.perf_counter()
        cg_pairs = [
            (i, *cg_entries[i], *cgw_entries[i])
            for i in range(len(cg_entries))
        ]
        cg_tasks = [
            (str(RAW_DIR / "CG_.ARC"), str(RAW_DIR / "CGW.ARC"), ch)
            for ch in chunk_list(cg_pairs, args.workers * 2)
        ]
        cgw_meta: dict[str, Any] = {}
        cg_bytes_total = 0
        cgw_patch_bytes_total = 0
        identical_count = 0
        patch_count = 0
        ratio_sum = 0.0
        for batch in pool.map(_worker_cg_pair_chunk, cg_tasks):
            for item in batch:
                ce = item["cg_entry"]
                writer.add(
                    ce["key"],
                    ce["kind"],
                    ce["payload"],
                    flags=ce["flags"],
                    orig_w=ce["orig_w"],
                    orig_h=ce["orig_h"],
                    crc32_val=ce["crc32"],
                )
                cg_bytes_total += len(ce["payload"])
                pi = item["patch_info"]
                cgw_meta[item["cg_name"]] = pi
                if pi["identical"]:
                    identical_count += 1
                else:
                    patch_count += 1
                    ratio_sum += pi["diff_ratio"]
                    pe = item["patch_entry"]
                    writer.add(
                        pe["key"],
                        pe["kind"],
                        pe["payload"],
                        flags=pe["flags"],
                        orig_w=pe["orig_w"],
                        orig_h=pe["orig_h"],
                        crc32_val=pe["crc32"],
                    )
                    cgw_patch_bytes_total += len(pe["payload"])
        assert identical_count == 63 and patch_count == 518, f"CGW 分布异常: {identical_count}/{patch_count}"
        stats["CG_CGW"] = {
            "cg_count": len(cg_entries),
            "cg_webp_bytes": cg_bytes_total,
            "cgw_identical_count": identical_count,
            "cgw_patch_count": patch_count,
            "cgw_patch_bytes": cgw_patch_bytes_total,
            "cgw_avg_bbox_ratio": round(ratio_sum / patch_count, 4),
            "elapsed_sec": round(time.perf_counter() - t0, 2),
        }
        print(
            f"[build] CG_+CGW 完成: 581 CG ({cg_bytes_total/1048576:.2f} MiB) + "
            f"518 CGW补丁 ({cgw_patch_bytes_total/1048576:.2f} MiB, 均值面积 {100*ratio_sum/patch_count:.2f}%, "
            f"{stats['CG_CGW']['elapsed_sec']}s)"
        )

        # 3. SP_ (179 Tight-Trim 无损透明 WebP)
        t0 = time.perf_counter()
        sp_tasks = [(str(RAW_DIR / "SP_.ARC"), ch) for ch in chunk_list([(i, *e) for i, e in enumerate(sp_entries)], args.workers)]
        sp_meta: dict[str, Any] = {}
        sp_bytes_total = 0
        for batch in pool.map(_worker_sp_chunk, sp_tasks):
            for item in batch:
                writer.add(
                    item["key"],
                    item["kind"],
                    item["payload"],
                    flags=item["flags"],
                    orig_w=item["orig_w"],
                    orig_h=item["orig_h"],
                    crc32_val=item["crc32"],
                )
                sp_bytes_total += len(item["payload"])
                sp_meta[item["name"]] = {
                    "idx": item["idx"],
                    "key": item["key"],
                    "orig_w": item["orig_w"],
                    "orig_h": item["orig_h"],
                    "trim_x": item["trim_x"],
                    "trim_y": item["trim_y"],
                    "trim_w": item["trim_w"],
                    "trim_h": item["trim_h"],
                }
        stats["SP_"] = {
            "count": len(sp_entries),
            "webp_lossless_bytes": sp_bytes_total,
            "elapsed_sec": round(time.perf_counter() - t0, 2),
        }
        print(f"[build] SP_ 完成: {len(sp_entries)} 张无损透明 WebP ({sp_bytes_total/1048576:.2f} MiB, {stats['SP_']['elapsed_sec']}s)")

        # 4. PARTS (230 无损 WebP + 120 APS 元数据)
        t0 = time.perf_counter()
        parts_tasks = [(str(RAW_DIR / "PARTS.ARC"), ch) for ch in chunk_list([(i, *e) for i, e in enumerate(parts_entries)], args.workers)]
        parts_meta: dict[str, Any] = {}
        parts_bytes_total = 0
        aps_count = 0
        for batch in pool.map(_worker_parts_chunk, parts_tasks):
            for item in batch:
                writer.add(
                    item["key"],
                    item["kind"],
                    item["payload"],
                    flags=item["flags"],
                    orig_w=item["orig_w"],
                    orig_h=item["orig_h"],
                    crc32_val=item["crc32"],
                )
                parts_bytes_total += len(item["payload"])
                if item["aps"] is not None:
                    aps_count += 1
                parts_meta[item["name"]] = {
                    "idx": item["idx"],
                    "key": item["key"],
                    "w": item["orig_w"],
                    "h": item["orig_h"],
                    "src_fmt": item["src_fmt"],
                    "has_alpha": item["has_alpha"],
                    "aps": item["aps"],
                }
        stats["PARTS"] = {
            "count": len(parts_entries),
            "aps_count": aps_count,
            "webp_lossless_bytes": parts_bytes_total,
            "elapsed_sec": round(time.perf_counter() - t0, 2),
        }
        print(f"[build] PARTS 完成: {len(parts_entries)} 张 (含 {aps_count} APS, {parts_bytes_total/1048576:.2f} MiB, {stats['PARTS']['elapsed_sec']}s)")

    # 5. SCR (190 脚本零损直装)
    t0 = time.perf_counter()
    scr_bytes_total = 0
    with open(RAW_DIR / "SCR.ARC", "rb") as f:
        for name, fl, sz, doff in scr_entries:
            payload = read_wfl1_entry(f, fl, sz, doff)
            writer.add(f"scr/{name}", KIND_RAW, payload)
            scr_bytes_total += len(payload)
    stats["SCR"] = {
        "count": len(scr_entries),
        "bytes": scr_bytes_total,
        "elapsed_sec": round(time.perf_counter() - t0, 2),
    }

    # 6. 音频全量零损直装 (BGM 17 + VO1 3529 + VO2 3959 + WAV 83 = 7588 Ogg)
    t0 = time.perf_counter()
    audio_total_count = 0
    audio_total_bytes = 0
    for stem, prefix, entries in [
        ("BGM", "bgm", bgm_entries),
        ("VO1", "vo1", vo1_entries),
        ("VO2", "vo2", vo2_entries),
        ("WAV", "wav", wav_entries),
    ]:
        with open(RAW_DIR / f"{stem}.ARC", "rb") as f:
            for name, fl, sz, doff in entries:
                payload = read_wfl1_entry(f, fl, sz, doff)
                if payload[:4] != b"OggS":
                    raise ValueError(f"{stem}/{name} 非 OggS 头: {payload[:4]!r}")
                writer.add(f"{prefix}/{name}", KIND_OGG, payload)
                audio_total_count += 1
                audio_total_bytes += len(payload)
    stats["AUDIO"] = {
        "count": audio_total_count,
        "bytes": audio_total_bytes,
        "elapsed_sec": round(time.perf_counter() - t0, 2),
    }
    print(f"[build] 音频零损直装完成: {audio_total_count} 首 Ogg ({audio_total_bytes/1048576:.2f} MiB, {stats['AUDIO']['elapsed_sec']}s)")

    # 7. 双语文本清洗对齐 (19,623 / 31,613)
    t0 = time.perf_counter()
    bilingual_pack, story_chars = build_bilingual_pack()
    bilingual_json_bytes = json.dumps(bilingual_pack, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    writer.add("meta/bilingual_tblstr.json", KIND_JSON, bilingual_json_bytes)
    stats["BILINGUAL"] = {
        "entry_count": bilingual_pack["entry_count"],
        "sub_count": bilingual_pack["sub_count"],
        "translated_count": bilingual_pack["translated_count"],
        "unique_story_chars": len(story_chars),
        "json_bytes": len(bilingual_json_bytes),
        "elapsed_sec": round(time.perf_counter() - t0, 2),
    }
    print(
        f"[build] 双语文本包完成: {bilingual_pack['entry_count']}/{bilingual_pack['sub_count']} "
        f"(剧情字符并集 {len(story_chars)}, {len(bilingual_json_bytes)/1048576:.2f} MiB)"
    )

    # 8. 中日合集子集字体
    t0 = time.perf_counter()
    font_path, font_bytes, font_meta = build_subset_font(story_chars, OUT_DIR)
    writer.add(f"font/{font_path.name}", KIND_FONT, font_bytes)
    stats["FONT"] = {**font_meta, "elapsed_sec": round(time.perf_counter() - t0, 2)}
    print(
        f"[build] 子集字体完成: {font_path.name} ({len(font_bytes)/1048576:.2f} MiB, "
        f"字形={font_meta['glyph_count']}, 剧情缺字=0, {stats['FONT']['elapsed_sec']}s)"
    )

    # 9. 写入全部元数据 JSON
    meta_blobs = {
        "meta/bg_meta.json": bg_meta,
        "meta/cgw_patches.json": cgw_meta,
        "meta/sp_meta.json": sp_meta,
        "meta/sp_face_coords.json": SP_FACE_COORDS,
        "meta/parts_meta.json": parts_meta,
        "meta/font_meta.json": font_meta,
    }
    for key, obj in meta_blobs.items():
        b = json.dumps(obj, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
        writer.add(key, KIND_JSON, b)

    # 10. 原子落盘 toriko.tnhpak
    pak_size = writer.finalize()
    print(f"[build] toriko.tnhpak 封包落盘完成: {pak_size/1048576:.2f} MiB ({len(writer.records)} 条目)")

    # 11. 转码 OP 视频
    src_mpg = RAW_DIR / "Toriko_OP800_M.mpg"
    if args.skip_video and ogv_path.exists() and ogv_path.stat().st_size > 1_000_000:
        stats["OP_VIDEO"] = {
            "skipped": True,
            "dst_bytes": ogv_path.stat().st_size,
        }
        print(f"[build] 跳过 OP 转码（复用已有 {ogv_path.name}: {ogv_path.stat().st_size/1048576:.2f} MiB）")
    else:
        print(f"[build] 正在转码 OP 视频 {src_mpg.name} -> {ogv_path.name} ...")
        stats["OP_VIDEO"] = transcode_op_video(src_mpg, ogv_path)
        print(
            f"[build] OP 转码完成: {stats['OP_VIDEO']['dst_bytes']/1048576:.2f} MiB "
            f"({stats['OP_VIDEO']['elapsed_sec']}s)"
        )

    total_elapsed = round(time.perf_counter() - t_start, 2)
    report = {
        "pak_path": str(pak_path),
        "pak_bytes": pak_size,
        "pak_entries": len(writer.records),
        "ogv_path": str(ogv_path),
        "ogv_bytes": ogv_path.stat().st_size,
        "font_path": str(font_path),
        "total_byoa_bytes": pak_size + ogv_path.stat().st_size,
        "total_elapsed_sec": total_elapsed,
        "stats": stats,
    }
    report_path = OUT_DIR / "build_manifest_report.json"
    report_path.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    print(
        f"[build] 全部完成 ({total_elapsed}s) | 总 BYOA 体积: {report['total_byoa_bytes']/1048576:.2f} MiB "
        f"| 报表: {report_path}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
