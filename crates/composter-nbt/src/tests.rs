use crate::*;

fn roundtrip(tag: &Tag) {
    let mut buf = Vec::new();
    write_network(tag, &mut buf).unwrap();
    let mut slice = &buf[..];
    let back = read_network(&mut slice, Limits::default()).unwrap();
    assert!(slice.is_empty());
    assert_eq!(&back, tag);

    let mut buf = Vec::new();
    write_named("root", tag, &mut buf).unwrap();
    let mut slice = &buf[..];
    let (name, back) = read_named(&mut slice, Limits::default()).unwrap();
    assert_eq!(name, "root");
    assert_eq!(&back, tag);
}

#[test]
fn roundtrip_all_types() {
    let tag = Tag::Compound(
        Compound::new()
            .with("b", 1i8)
            .with("s", 2i16)
            .with("i", 3i32)
            .with("l", 4i64)
            .with("f", 1.5f32)
            .with("d", -2.25f64)
            .with("ba", Tag::ByteArray(vec![1, -2, 3]))
            .with("str", "héllo \u{0} \u{1F600}")
            .with("list", Tag::List(vec![Tag::Int(1), Tag::Int(2)]))
            .with("empty", Tag::List(vec![]))
            .with("ia", vec![1i32, -1])
            .with("la", vec![i64::MIN, i64::MAX])
            .with("nested", Compound::new().with("x", true)),
    );
    roundtrip(&tag);
}

#[test]
fn roundtrip_scalars_as_root() {
    roundtrip(&Tag::string("plain text component"));
    roundtrip(&Tag::Int(7));
    roundtrip(&Tag::List(vec![Tag::string("a"), Tag::string("b")]));
}

#[test]
fn network_form_has_no_name() {
    let mut buf = Vec::new();
    write_network(&Tag::Compound(Compound::new()), &mut buf).unwrap();
    assert_eq!(buf, [10, 0]);
    let mut buf = Vec::new();
    write_network(&Tag::string("hi"), &mut buf).unwrap();
    assert_eq!(buf, [8, 0, 2, b'h', b'i']);
}

#[test]
fn end_marker() {
    let mut buf = Vec::new();
    write_network_optional(None, &mut buf).unwrap();
    assert_eq!(buf, [0]);
    let mut slice = &buf[..];
    assert_eq!(
        read_network_optional(&mut slice, Limits::default()).unwrap(),
        None
    );
    let mut slice = &buf[..];
    assert_eq!(
        read_network(&mut slice, Limits::default()),
        Err(NbtError::BadRoot(0))
    );
}

#[test]
fn modified_utf8() {
    let mut buf = Vec::new();
    write_network(&Tag::string("\u{0}\u{1F600}"), &mut buf).unwrap();
    // NUL -> C0 80, U+1F600 -> surrogate pair ED A0 BD ED B8 80
    assert_eq!(&buf[3..], [0xC0, 0x80, 0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80]);
}

#[test]
fn mixed_list_rejected_on_write() {
    let mut buf = Vec::new();
    let t = Tag::List(vec![Tag::Int(1), Tag::Byte(1)]);
    assert_eq!(write_network(&t, &mut buf), Err(NbtError::MixedList));
}

#[test]
fn truncated_input_errors() {
    let mut buf = Vec::new();
    write_network(&Tag::Compound(Compound::new().with("a", "bcd")), &mut buf).unwrap();
    for cut in 0..buf.len() {
        let mut slice = &buf[..cut];
        assert!(
            read_network(&mut slice, Limits::default()).is_err(),
            "cut {cut}"
        );
    }
}

#[test]
fn huge_declared_length_does_not_allocate() {
    // long array claiming i32::MAX elements with no data
    let data = [12u8, 0x7F, 0xFF, 0xFF, 0xFF];
    let mut slice = &data[..];
    assert!(read_network(&mut slice, Limits::default()).is_err());
    // negative length
    let data = [11u8, 0xFF, 0xFF, 0xFF, 0xFF];
    let mut slice = &data[..];
    assert_eq!(
        read_network(&mut slice, Limits::default()),
        Err(NbtError::NegativeLength(-1))
    );
}

#[test]
fn depth_limit() {
    // 600 nested single-element lists
    let mut data = Vec::new();
    data.push(9u8);
    for _ in 0..600 {
        data.extend_from_slice(&[9, 0, 0, 0, 1]);
    }
    let mut slice = &data[..];
    assert_eq!(
        read_network(&mut slice, Limits::default()),
        Err(NbtError::TooDeep(512))
    );
}

#[test]
fn quota_limit() {
    let mut buf = Vec::new();
    write_network(&Tag::ByteArray(vec![0; 1000]), &mut buf).unwrap();
    let limits = Limits {
        max_depth: 512,
        max_bytes: 100,
    };
    let mut slice = &buf[..];
    assert_eq!(
        read_network(&mut slice, limits),
        Err(NbtError::QuotaExceeded(100))
    );
}

#[test]
fn unknown_type_and_bad_string() {
    let mut slice = &[99u8][..];
    assert_eq!(
        read_network(&mut slice, Limits::default()),
        Err(NbtError::UnknownTagType(99))
    );
    // string with invalid continuation byte
    let mut slice = &[8u8, 0, 2, 0xC3, 0x28][..];
    assert_eq!(
        read_network(&mut slice, Limits::default()),
        Err(NbtError::InvalidString)
    );
}

mod le_tests {
    use crate::*;

    fn sample() -> Tag {
        Tag::Compound(
            Compound::new()
                .with("b", -3i8)
                .with("s", -300i16)
                .with("i", -70000i32)
                .with("l", i64::MIN)
                .with("l2", 1i64 << 40)
                .with("f", 1.5f32)
                .with("d", -2.25f64)
                .with("ba", Tag::ByteArray(vec![1, -2, 3]))
                .with("str", "héllo \u{1F600}")
                .with("list", Tag::List(vec![Tag::Int(1), Tag::Int(-2)]))
                .with("empty", Tag::List(vec![]))
                .with("ia", vec![1i32, -1, i32::MAX, i32::MIN])
                .with("la", vec![i64::MIN, i64::MAX, 0])
                .with("nested", Compound::new().with("x", true)),
        )
    }

    #[test]
    fn roundtrip_both_formats() {
        for format in [LeFormat::LittleEndian, LeFormat::NetworkLittleEndian] {
            let tag = sample();
            let mut buf = Vec::new();
            write_le("root", &tag, format, &mut buf).unwrap();
            let mut s = &buf[..];
            let (name, back) = read_le(&mut s, format, Limits::default()).unwrap();
            assert!(s.is_empty());
            assert_eq!(name, "root");
            assert_eq!(back, tag);
        }
    }

    #[test]
    fn known_bytes() {
        // Empty root compound: type 10, empty name, END.
        let mut buf = Vec::new();
        write_le(
            "",
            &Tag::Compound(Compound::new()),
            LeFormat::NetworkLittleEndian,
            &mut buf,
        )
        .unwrap();
        assert_eq!(buf, [10, 0, 0]);
        let mut buf = Vec::new();
        write_le(
            "",
            &Tag::Compound(Compound::new()),
            LeFormat::LittleEndian,
            &mut buf,
        )
        .unwrap();
        assert_eq!(buf, [10, 0, 0, 0]);
        // Int(1) under key "a" in network form is zigzag(1) = 2.
        let mut buf = Vec::new();
        write_le(
            "",
            &Tag::Compound(Compound::new().with("a", 1i32)),
            LeFormat::NetworkLittleEndian,
            &mut buf,
        )
        .unwrap();
        assert_eq!(buf, [10, 0, 3, 1, b'a', 2, 0]);
        // Same in disk form: fixed little-endian int and u16 lengths.
        let mut buf = Vec::new();
        write_le(
            "",
            &Tag::Compound(Compound::new().with("a", 1i32)),
            LeFormat::LittleEndian,
            &mut buf,
        )
        .unwrap();
        assert_eq!(buf, [10, 0, 0, 3, 1, 0, b'a', 1, 0, 0, 0, 0]);
    }

    #[test]
    fn concatenated_roots_and_end_marker() {
        let mut buf = Vec::new();
        for i in 0..3 {
            write_le(
                "",
                &Tag::Compound(Compound::new().with("n", i)),
                LeFormat::NetworkLittleEndian,
                &mut buf,
            )
            .unwrap();
        }
        let all = read_le_all(&buf, LeFormat::NetworkLittleEndian, Limits::default()).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[2].1.as_compound().unwrap().get_i32("n"), Some(2));
        let mut s: &[u8] = &[0];
        assert_eq!(
            read_le_optional(&mut s, LeFormat::LittleEndian, Limits::default()).unwrap(),
            None
        );
    }

    #[test]
    fn malformed_input_is_rejected() {
        for format in [LeFormat::LittleEndian, LeFormat::NetworkLittleEndian] {
            let mut good = Vec::new();
            write_le("r", &sample(), format, &mut good).unwrap();
            // Every truncation fails cleanly.
            for cut in 0..good.len() {
                let mut s = &good[..cut];
                assert!(read_le(&mut s, format, Limits::default()).is_err());
            }
            // Arbitrary byte soup never panics.
            let mut x = 0x2545F491u32;
            for _ in 0..2000 {
                let mut junk = vec![10u8, 0, 0];
                for _ in 0..24 {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    junk.push(x as u8);
                }
                let mut s = &junk[..];
                let _ = read_le(&mut s, format, Limits::default());
            }
        }
        // Huge declared list length against a tiny input.
        let mut s: &[u8] = &[9, 0, 9, 1, 0xFE, 0xFF, 0xFF, 0xFF, 0x0F];
        assert!(read_le(&mut s, LeFormat::NetworkLittleEndian, Limits::default()).is_err());
        // Depth limit.
        let mut deep = vec![9u8, 0, 9];
        for _ in 0..600 {
            deep.extend_from_slice(&[9, 1]);
        }
        let mut s = &deep[..];
        assert!(read_le(&mut s, LeFormat::NetworkLittleEndian, Limits::default()).is_err());
    }
}
