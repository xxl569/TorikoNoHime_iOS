//! Yane MSB-first 1-bit LZSS 原生极速解压器（同时导出 C ABI 供离线构建工具零拷贝调用）

/// 解压 Atelier Kaguya / yaneuraoGameSDK3rd 的 MSB-first LZSS 流
///
/// 规则实证：4096B 环形窗（初始全 0，初始写指针 rpos = 1）；
/// - `1` + 8-bit 字面量
/// - `0` + 12-bit 绝对偏移（0 终止）+ 4-bit 长度（拷贝 len + 2 字节）
#[inline]
pub fn decompress_into(comp: &[u8], out: &mut [u8]) -> usize {
    let unp = out.len();
    let n = comp.len();
    let mut ring = [0u8; 4096];
    let mut rpos: usize = 1;
    let mut opos: usize = 0;
    let mut pos: usize = 0;
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;

    #[inline(always)]
    fn read_bits(comp: &[u8], n: usize, pos: &mut usize, buf: &mut u32, bits: &mut u32, mut need: u32) -> Option<u32> {
        let mut val: u32 = 0;
        while need > 0 {
            if *bits == 0 {
                if *pos >= n {
                    return None;
                }
                *buf = comp[*pos] as u32;
                *pos += 1;
                *bits = 8;
            }
            let take = need.min(*bits);
            *bits -= take;
            val = (val << take) | ((*buf >> *bits) & ((1u32 << take) - 1));
            need -= take;
        }
        Some(val)
    }

    while opos < unp {
        if bits == 0 {
            if pos >= n {
                break;
            }
            buf = comp[pos] as u32;
            pos += 1;
            bits = 8;
        }
        bits -= 1;
        if ((buf >> bits) & 1) != 0 {
            let b = if bits == 0 {
                if pos >= n {
                    break;
                }
                let v = comp[pos];
                pos += 1;
                v
            } else {
                if pos >= n {
                    break;
                }
                let nb = comp[pos] as u32;
                pos += 1;
                let v = (((buf & ((1u32 << bits) - 1)) << (8 - bits)) | (nb >> bits)) as u8;
                buf = nb;
                v
            };
            out[opos] = b;
            opos += 1;
            ring[rpos] = b;
            rpos = (rpos + 1) & 0x0FFF;
        } else {
            let Some(mut off) = read_bits(comp, n, &mut pos, &mut buf, &mut bits, 12) else {
                break;
            };
            if off == 0 {
                break;
            }
            let Some(lval) = read_bits(comp, n, &mut pos, &mut buf, &mut bits, 4) else {
                break;
            };
            let length = ((lval as usize) + 2).min(unp - opos);
            for _ in 0..length {
                let b = ring[off as usize];
                off = (off + 1) & 0x0FFF;
                out[opos] = b;
                opos += 1;
                ring[rpos] = b;
                rpos = (rpos + 1) & 0x0FFF;
            }
        }
    }
    opos
}

/// C ABI 导出：供离线 Python 构建流水线通过 ctypes 零拷贝调用
#[no_mangle]
pub unsafe extern "C" fn yane_lzss_decompress(
    src: *const u8,
    src_len: usize,
    dst: *mut u8,
    dst_len: usize,
) -> usize {
    if src.is_null() || dst.is_null() || dst_len == 0 {
        return 0;
    }
    let comp = std::slice::from_raw_parts(src, src_len);
    let out = std::slice::from_raw_parts_mut(dst, dst_len);
    decompress_into(comp, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lzss_literal_and_backref() {
        // 构造位流：
        // 1 + 'A'(0x41), 1 + 'B'(0x42), 0 + off=1(12bit) + len=2(4bit, 拷贝4字节 "ABAB"), 0 + off=0(12bit 终止)
        let mut bits: Vec<u8> = Vec::new();
        let mut push_bits = |val: u32, cnt: u32| {
            for i in (0..cnt).rev() {
                bits.push(((val >> i) & 1) as u8);
            }
        };
        push_bits(1, 1);
        push_bits(b'A' as u32, 8);
        push_bits(1, 1);
        push_bits(b'B' as u32, 8);
        push_bits(0, 1);
        push_bits(1, 12);
        push_bits(2, 4); // length = 2 + 2 = 4
        push_bits(0, 1);
        push_bits(0, 12); // terminator

        let mut comp = Vec::new();
        for chunk in bits.chunks(8) {
            let mut b = 0u8;
            for (i, &bit) in chunk.iter().enumerate() {
                b |= bit << (7 - i);
            }
            comp.push(b);
        }
        let mut out = [0u8; 6];
        let n = decompress_into(&comp, &mut out);
        assert_eq!(n, 6);
        assert_eq!(&out, b"ABABAB");
    }
}
