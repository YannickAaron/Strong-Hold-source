//! His release zip -> its pictures and tables by name. They sit as resources in a .NET DLL in the zip. The DLL is only
//! read, never run.
use std::collections::HashMap;
use std::io::Read;

pub type Files = HashMap<String, Vec<u8>>;

const DLL: &str = "CrusaderInteriors.Core.dll";
/// Far above his DLL (68 MB): a broken or hostile zip must not fill the memory.
const MAX: u64 = 256 << 20;

fn int(d: &[u8], at: usize, n: usize) -> Option<usize> {
    d.get(at..at.checked_add(n)?).map(|b| b.iter().rev().fold(0, |v, &x| v << 8 | x as usize))
}

pub fn open(zip: &[u8]) -> Result<Files, String> {
    resources(&dll(zip)?).filter(|f| !f.is_empty()).ok_or("this version of Building Interiors can't be read".into())
}

/// The DLL in the zip. shortcut: no ZIP64, upgrade if his zip ever passes 4 GB.
pub fn dll(z: &[u8]) -> Result<Vec<u8>, String> {
    let bad = || "not a zip file, or a broken one".to_string();
    let end = (0..z.len().saturating_sub(21)).rev().take(65_557).find(|&o| z[o..o + 4] == *b"PK\x05\x06").ok_or_else(bad)?;
    let get = |at, n| int(z, at, n).ok_or_else(bad);
    let (count, mut at) = (get(end + 10, 2)?, get(end + 16, 4)?);
    for _ in 0..count {
        let (method, packed, size, name, extra, note, local) =
            (get(at + 10, 2)?, get(at + 20, 4)?, get(at + 24, 4)?, get(at + 28, 2)?, get(at + 30, 2)?, get(at + 32, 2)?, get(at + 42, 4)?);
        let path = z.get(at + 46..at + 46 + name).ok_or_else(bad)?;
        at += 46 + name + extra + note;
        if !path.ends_with(DLL.as_bytes()) { continue; }
        let start = local + 30 + get(local + 26, 2)? + get(local + 28, 2)?;
        let data = z.get(start..start + packed).ok_or_else(bad)?;
        let mut out = vec![];
        match method {
            0 => out.extend(data),
            8 => { flate2::read::DeflateDecoder::new(data).take(MAX).read_to_end(&mut out).map_err(|_| bad())?; }
            _ => return Err(bad()),
        }
        return if out.len() == size { Ok(out) } else { Err(bad()) };
    }
    Err("this is not Lionbanner's Building Interiors".into())
}

/// The DLL's embedded files (ECMA-335: the CLI header's resources, named by the ManifestResource table).
fn resources(d: &[u8]) -> Option<Files> {
    let (w, l) = (|at| int(d, at, 2), |at| int(d, at, 4));
    let pe = l(0x3c)?;
    if d.get(pe..pe + 4)? != b"PE\0\0" { return None; }
    let (sections, header) = (w(pe + 6)?, pe + 24);
    let table = header + w(pe + 20)?;
    let at = |rva: usize| (0..sections).find_map(|k| {
        let s = table + 40 * k;
        let (len, start) = (l(s + 8)?.max(l(s + 16)?), l(s + 12)?);
        (start..start + len).contains(&rva).then_some(rva - start + l(s + 20)?)
    });
    let cli = at(l(header + if w(header)? == 0x20b { 112 } else { 96 } + 14 * 8)?)?;
    let (meta, res, res_len) = (at(l(cli + 8)?)?, at(l(cli + 24)?)?, l(cli + 28)?);

    // each resource: its length, its bytes, the next one on a multiple of 8
    let (mut offsets, mut o) = (vec![], 0);
    while o < res_len {
        offsets.push(o);
        o = (o + 4 + l(res + o)?).next_multiple_of(8);
    }

    let mut s = meta + 16 + l(meta + 12)?;
    let (mut tables, mut strings) = (None, None);
    let n = w(s + 2)?;
    s += 4;
    for _ in 0..n {
        let (start, len) = (meta + l(s)?, l(s + 4)?);
        let name: Vec<u8> = d.get(s + 8..s + 40)?.iter().copied().take_while(|&b| b != 0).collect();
        match &name[..] { b"#~" => tables = Some((start, len)), b"#Strings" => strings = Some(start), _ => {} }
        s += 8 + (name.len() + 1).next_multiple_of(4);
    }
    let ((tables, len), strings) = (tables?, strings?);
    let wide = if d.get(tables + 6)? & 1 == 1 { 4 } else { 2 };
    // A row is: offset u32, flags u32, name, implementation. Its table comes after 40 others of all sizes; instead of
    // measuring those, look for the one place where all the offsets stand a row apart.
    let (row, first) = [10 + wide, 12 + wide].into_iter()
        .find_map(|row| (tables..tables + len).find(|p| offsets.iter().enumerate().all(|(k, &o)| l(p + k * row) == Some(o))).map(|p| (row, p)))?;
    offsets.iter().enumerate().map(|(k, &o)| {
        let name: Vec<u8> = d.get(strings + int(d, first + k * row + 8, wide)?..)?.iter().copied().take_while(|&b| b != 0).collect();
        Some((String::from_utf8(name).ok()?, d.get(res + o + 4..res + o + 4 + l(res + o)?)?.to_vec()))
    }).collect()
}

/// Broken input ends in an error, not a panic. (His real zip: pack.rs `his_zip`.)
#[test]
fn garbage() {
    assert!(open(b"").is_err() && open(&[0; 100]).is_err());
    let mut z = b"PK\x05\x06".to_vec();
    z.extend([0, 0, 0, 0, 1, 0, 1, 0, 0xff, 0xff, 0xff, 0x7f, 0xff, 0xff, 0xff, 0x7f, 0, 0]);
    assert!(open(&z).is_err(), "a directory outside the file");
    assert!(resources(b"MZ").is_none());
}
