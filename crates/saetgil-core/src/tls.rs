pub const MAX_CLIENT_HELLO_TEE: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientHelloInfo {
    pub record_version: [u8; 2],
    pub sni_range_in_handshake: Option<(usize, usize)>,
    pub has_early_data: bool,
}

pub fn reassemble_handshake_records(raw: &[u8]) -> Option<([u8; 2], Vec<u8>)> {
    if raw.len() < 5 || raw[0] != 0x16 {
        return None;
    }
    let record_version = [raw[1], raw[2]];
    let mut pos = 0usize;
    let mut hs = Vec::new();

    while pos + 5 <= raw.len() && raw[pos] == 0x16 {
        let rec_len = u16::from_be_bytes([raw[pos + 3], raw[pos + 4]]) as usize;
        let body_start = pos + 5;
        let body_end = body_start.checked_add(rec_len)?;
        if rec_len == 0 || body_end > raw.len() {
            break;
        }
        hs.extend_from_slice(&raw[body_start..body_end]);
        pos = body_end;
    }

    if hs.len() < 42 || hs[0] != 0x01 {
        return None;
    }
    let hs_len = ((hs[1] as usize) << 16) | ((hs[2] as usize) << 8) | (hs[3] as usize);
    if hs.len() < 4 + hs_len {
        return None;
    }
    hs.truncate(4 + hs_len);
    Some((record_version, hs))
}

pub fn parse_client_hello(raw: &[u8]) -> Option<(ClientHelloInfo, Vec<u8>)> {
    let (record_version, hs) = reassemble_handshake_records(raw)?;
    // Skip handshake header(4) + legacy_version(2) + random(32)
    let mut pos = 38usize;
    if pos >= hs.len() {
        return None;
    }

    let sid_len = hs[pos] as usize;
    pos = pos.checked_add(1 + sid_len)?;
    if pos + 2 > hs.len() {
        return None;
    }

    let cs_len = u16::from_be_bytes([hs[pos], hs[pos + 1]]) as usize;
    pos = pos.checked_add(2 + cs_len)?;
    if pos >= hs.len() {
        return None;
    }

    let comp_len = hs[pos] as usize;
    pos = pos.checked_add(1 + comp_len)?;
    if pos == hs.len() {
        return Some((
            ClientHelloInfo {
                record_version,
                sni_range_in_handshake: None,
                has_early_data: false,
            },
            hs,
        ));
    }
    if pos + 2 > hs.len() {
        return None;
    }

    let exts_len = u16::from_be_bytes([hs[pos], hs[pos + 1]]) as usize;
    pos += 2;
    let exts_end = pos.checked_add(exts_len)?;
    if exts_end > hs.len() {
        return None;
    }

    let mut sni_range_in_handshake = None;
    let mut has_early_data = false;

    while pos + 4 <= exts_end {
        let ext_type = u16::from_be_bytes([hs[pos], hs[pos + 1]]);
        let ext_len = u16::from_be_bytes([hs[pos + 2], hs[pos + 3]]) as usize;
        let data_start = pos + 4;
        let data_end = data_start.checked_add(ext_len)?;
        if data_end > exts_end {
            return None;
        }

        if ext_type == 0x002a {
            has_early_data = true;
        } else if ext_type == 0x0000 && ext_len >= 5 {
            let list_len = u16::from_be_bytes([hs[data_start], hs[data_start + 1]]) as usize;
            let mut lpos = data_start + 2;
            let lend = (lpos + list_len).min(data_end);
            while lpos + 3 <= lend {
                let name_type = hs[lpos];
                let name_len = u16::from_be_bytes([hs[lpos + 1], hs[lpos + 2]]) as usize;
                let nstart = lpos + 3;
                let nend = nstart.checked_add(name_len)?;
                if nend > lend {
                    break;
                }
                if name_type == 0x00 && name_len >= 2 {
                    sni_range_in_handshake = Some((nstart, nend));
                    break;
                }
                lpos = nend;
            }
        }
        pos = data_end;
    }

    Some((
        ClientHelloInfo {
            record_version,
            sni_range_in_handshake,
            has_early_data,
        },
        hs,
    ))
}

/// Splits a valid ClientHello (without 0-RTT early_data) into two valid TLS 0x16 records
/// across the midpoint of the SNI hostname (or offset 2 fallback if SNI is absent).
pub fn split_client_hello_records(raw: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let (info, hs) = parse_client_hello(raw)?;
    if info.has_early_data || hs.len() < 4 {
        return None;
    }

    let split = match info.sni_range_in_handshake {
        Some((start, end)) if end > start + 1 => (start + end) / 2,
        _ => 2usize.min(hs.len() / 2),
    };
    if split == 0 || split >= hs.len() {
        return None;
    }

    let ver = info.record_version;
    let left = &hs[..split];
    let right = &hs[split..];

    let mut rec1 = Vec::with_capacity(5 + left.len());
    rec1.extend_from_slice(&[
        0x16,
        ver[0],
        ver[1],
        ((left.len() >> 8) & 0xff) as u8,
        (left.len() & 0xff) as u8,
    ]);
    rec1.extend_from_slice(left);

    let mut rec2 = Vec::with_capacity(5 + right.len());
    rec2.extend_from_slice(&[
        0x16,
        ver[0],
        ver[1],
        ((right.len() >> 8) & 0xff) as u8,
        (right.len() & 0xff) as u8,
    ]);
    rec2.extend_from_slice(right);

    Some((rec1, rec2))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn build_synthetic_pq_client_hello(sni: &str, include_early_data: bool) -> Vec<u8> {
        let mut exts = Vec::new();
        // Randomized order: put a large PQ key_share (1,216 bytes) BEFORE SNI
        let pq_payload = vec![0xab; 1280];
        exts.extend_from_slice(&0x0033u16.to_be_bytes());
        exts.extend_from_slice(&(pq_payload.len() as u16).to_be_bytes());
        exts.extend_from_slice(&pq_payload);

        // Padding to reach ~1,850 bytes total
        let pad_payload = vec![0x00; 450];
        exts.extend_from_slice(&0x0015u16.to_be_bytes());
        exts.extend_from_slice(&(pad_payload.len() as u16).to_be_bytes());
        exts.extend_from_slice(&pad_payload);

        // SNI extension (0x0000) placed deep after PQ key_share
        let sni_bytes = sni.as_bytes();
        let entry_len = 1 + 2 + sni_bytes.len();
        let ext0_len = 2 + entry_len;
        exts.extend_from_slice(&0x0000u16.to_be_bytes());
        exts.extend_from_slice(&(ext0_len as u16).to_be_bytes());
        exts.extend_from_slice(&(entry_len as u16).to_be_bytes());
        exts.push(0x00);
        exts.extend_from_slice(&(sni_bytes.len() as u16).to_be_bytes());
        exts.extend_from_slice(sni_bytes);

        if include_early_data {
            exts.extend_from_slice(&0x002au16.to_be_bytes());
            exts.extend_from_slice(&0u16.to_be_bytes());
        }

        let mut hs_body = Vec::new();
        hs_body.extend_from_slice(&[0x03, 0x03]); // legacy_version
        hs_body.extend_from_slice(&[0x11; 32]); // random
        hs_body.push(32); // session id len
        hs_body.extend_from_slice(&[0x22; 32]);
        hs_body.extend_from_slice(&4u16.to_be_bytes()); // cipher suites len
        hs_body.extend_from_slice(&[0x13, 0x01, 0x13, 0x02]);
        hs_body.push(1);
        hs_body.push(0); // compression
        hs_body.extend_from_slice(&(exts.len() as u16).to_be_bytes());
        hs_body.extend_from_slice(&exts);

        let hs_len = hs_body.len();
        let mut hs = Vec::with_capacity(4 + hs_len);
        hs.push(0x01);
        hs.push(((hs_len >> 16) & 0xff) as u8);
        hs.push(((hs_len >> 8) & 0xff) as u8);
        hs.push((hs_len & 0xff) as u8);
        hs.extend_from_slice(&hs_body);

        let mut rec = Vec::with_capacity(5 + hs.len());
        rec.extend_from_slice(&[
            0x16,
            0x03,
            0x01,
            ((hs.len() >> 8) & 0xff) as u8,
            (hs.len() & 0xff) as u8,
        ]);
        rec.extend_from_slice(&hs);
        rec
    }

    #[test]
    fn test_pq_client_hello_sni_split_and_early_data_exclusion() {
        let sni = "sni-block.saetgil.test";
        let raw = build_synthetic_pq_client_hello(sni, false);
        assert!(raw.len() > 1800, "PQ ClientHello should exceed 1800 bytes");

        let (rec1, rec2) = split_client_hello_records(&raw).expect("must split PQ ClientHello");
        assert_eq!(rec1[0], 0x16);
        assert_eq!(rec2[0], 0x16);

        // Neither record alone contains the full SNI hostname
        assert!(!rec1.windows(sni.len()).any(|w| w == sni.as_bytes()));
        assert!(!rec2.windows(sni.len()).any(|w| w == sni.as_bytes()));

        // Reassembled handshake equals original payload byte-for-byte
        let mut combined = rec1.clone();
        combined.extend_from_slice(&rec2);
        let (_, hs_orig) = reassemble_handshake_records(&raw).unwrap();
        let (_, hs_re) = reassemble_handshake_records(&combined).unwrap();
        assert_eq!(hs_orig, hs_re);

        // 0-RTT early_data must NOT be split
        let raw_0rtt = build_synthetic_pq_client_hello(sni, true);
        assert!(split_client_hello_records(&raw_0rtt).is_none());
    }
}
