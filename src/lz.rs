//! The LZ format CG100+ unpacks while it saves an upload (~/dev/cg100-addins lib/remote.c cg_lz_unpack).
//! `pack` is cgos/tools/lzpack.py in Rust: 32 KiB blocks, each [packed length BE][length BE][LZ data].
//! `unpack` is the calculator's C unpacker, kept here so the selftest checks what the calculator would do.

use std::collections::HashMap;

pub const BLOCK: usize = 32768;

fn len_bytes(out: &mut Vec<u8>, mut n: usize) {
    while n >= 255 {
        out.push(255);
        n -= 255;
    }
    out.push(n as u8);
}

/// One block: tokens of (literal count << 4 | match length - 4), the literals, a 2-byte LE offset back.
pub fn pack_block(src: &[u8]) -> Vec<u8> {
    let n = src.len();
    let mut out = Vec::with_capacity(n);
    let mut table: HashMap<[u8; 4], usize> = HashMap::new();
    let key = |i: usize| -> [u8; 4] { src[i..i + 4].try_into().unwrap() };
    let (mut i, mut anchor) = (0usize, 0usize);
    while i + 4 <= n {
        let cand = table.insert(key(i), i);
        match cand {
            Some(c) if i - c <= 65535 => {
                let mut ml = 4;
                while i + ml < n && src[c + ml] == src[i + ml] {
                    ml += 1;
                }
                let lit = i - anchor;
                out.push(((lit.min(15) as u8) << 4) | (ml - 4).min(15) as u8);
                if lit >= 15 {
                    len_bytes(&mut out, lit - 15);
                }
                out.extend_from_slice(&src[anchor..i]);
                out.extend_from_slice(&((i - c) as u16).to_le_bytes());
                if ml - 4 >= 15 {
                    len_bytes(&mut out, ml - 4 - 15);
                }
                for j in i + 1..(i + ml).min(n.saturating_sub(3)) {
                    table.insert(key(j), j);
                }
                i += ml;
                anchor = i;
            }
            _ => i += 1,
        }
    }
    let lit = n - anchor;
    out.push((lit.min(15) as u8) << 4);
    if lit >= 15 {
        len_bytes(&mut out, lit - 15);
    }
    out.extend_from_slice(&src[anchor..]);
    out
}

pub fn pack(data: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    for raw in data.chunks(BLOCK) {
        let c = pack_block(raw);
        out.extend_from_slice(&(c.len() as u32).to_be_bytes());
        out.extend_from_slice(&(raw.len() as u32).to_be_bytes());
        out.extend(c);
    }
    out
}

/// cg_lz_unpack, line for line: None where the C code returns -1.
pub fn unpack_block(s: &[u8], dmax: usize) -> Option<Vec<u8>> {
    let (mut i, se) = (0usize, s.len());
    let mut d: Vec<u8> = Vec::with_capacity(dmax);
    while i < se {
        let tok = s[i] as usize;
        i += 1;
        let mut lit = tok >> 4;
        if lit == 15 {
            loop {
                let b = *s.get(i)? as usize;
                i += 1;
                lit += b;
                if b != 255 {
                    break;
                }
            }
        }
        if lit > se - i || lit > dmax - d.len() {
            return None;
        }
        d.extend_from_slice(&s[i..i + lit]);
        i += lit;
        if i >= se {
            break;
        }
        if se - i < 2 {
            return None;
        }
        let off = s[i] as usize | (s[i + 1] as usize) << 8;
        let mut ml = (tok & 15) + 4;
        i += 2;
        if tok & 15 == 15 {
            loop {
                let b = *s.get(i)? as usize;
                i += 1;
                ml += b;
                if b != 255 {
                    break;
                }
            }
        }
        if off == 0 || off > d.len() || ml > dmax - d.len() {
            return None;
        }
        for _ in 0..ml {
            d.push(d[d.len() - off]);
        }
    }
    Some(d)
}

/// put_save_packed without the file writes: the bytes CG100+ would save, or why it would stop
/// (its return codes -201, -202, -203).
pub fn unpack(packed: &[u8], total: usize) -> Result<Vec<u8>, i32> {
    let (mut at, mut out) = (0usize, vec![]);
    while at + 8 <= packed.len() {
        let clen = u32::from_be_bytes(packed[at..at + 4].try_into().unwrap()) as usize;
        let rlen = u32::from_be_bytes(packed[at + 4..at + 8].try_into().unwrap()) as usize;
        at += 8;
        if clen > packed.len() - at || rlen > BLOCK {
            return Err(-201);
        }
        match unpack_block(&packed[at..at + clen], rlen) {
            Some(b) if b.len() == rlen => out.extend(b),
            _ => return Err(-202),
        }
        at += clen;
    }
    if out.len() == total { Ok(out) } else { Err(-203) }
}
