use super::*;

fn varint_roundtrip(v: i32) {
    let mut buf = Vec::new();
    buf.put_varint(v);
    assert_eq!(buf.len(), varint_len(v));
    let mut r = Reader::new(&buf);
    assert_eq!(r.varint().unwrap(), v);
    assert!(r.is_empty());
}

#[test]
fn varint_edges() {
    for v in [
        0,
        1,
        127,
        128,
        255,
        2097151,
        2097152,
        i32::MAX,
        -1,
        i32::MIN,
    ] {
        varint_roundtrip(v);
    }
    let mut b = Vec::new();
    b.put_varint(-1);
    assert_eq!(b, [0xFF, 0xFF, 0xFF, 0xFF, 0x0F]);
    let mut b = Vec::new();
    b.put_varint(300);
    assert_eq!(b, [0xAC, 0x02]);
}

#[test]
fn varint_malformed() {
    assert_eq!(
        Reader::new(&[0x80; 5]).varint(),
        Err(DecodeError::VarIntTooLong)
    );
    assert_eq!(Reader::new(&[0x80, 0x80]).varint(), Err(DecodeError::Eof));
    assert_eq!(Reader::new(&[]).varint(), Err(DecodeError::Eof));
    assert_eq!(
        Reader::new(&[0x80; 10]).varlong(),
        Err(DecodeError::VarIntTooLong)
    );
}

#[test]
fn varlong_roundtrip() {
    for v in [0i64, 1, -1, i64::MAX, i64::MIN, 1 << 40] {
        let mut b = Vec::new();
        b.put_varlong(v);
        assert_eq!(Reader::new(&b).varlong().unwrap(), v);
    }
}

#[test]
fn strings() {
    let mut b = Vec::new();
    b.put_string("héllo 😀", 32).unwrap();
    assert_eq!(Reader::new(&b).string(32).unwrap(), "héllo 😀");
    // too long on encode
    assert!(matches!(
        Vec::new().put_string("abcd", 3),
        Err(EncodeError::StringTooLong { .. })
    ));
    // too long on decode: declared length beyond max*3
    let mut b = Vec::new();
    b.put_varint(100);
    b.extend_from_slice(&[b'a'; 100]);
    assert!(Reader::new(&b).string(10).is_err());
    // declared length longer than data
    let mut b = Vec::new();
    b.put_varint(10);
    b.extend_from_slice(b"abc");
    assert_eq!(Reader::new(&b).string(10), Err(DecodeError::Eof));
    // invalid utf-8
    assert_eq!(
        Reader::new(&[2, 0xC3, 0x28]).string(10),
        Err(DecodeError::InvalidUtf8)
    );
    // negative length
    let mut b = Vec::new();
    b.put_varint(-5);
    assert_eq!(Reader::new(&b).string(10), Err(DecodeError::NegativeLength));
    // 4-byte char counts as 2 UTF-16 units
    let mut b = Vec::new();
    b.put_string("😀", 2).unwrap();
    assert!(Vec::new().put_string("😀", 1).is_err());
}

#[test]
fn identifier() {
    assert_eq!(
        Identifier::parse("stone").unwrap().as_str(),
        "minecraft:stone"
    );
    assert_eq!(Identifier::parse("a:b/c").unwrap().as_str(), "a:b/c");
    assert!(Identifier::parse("Bad:x").is_err());
    assert!(Identifier::parse("a:").is_err());
    assert!(Identifier::parse("").is_err());
}

#[test]
fn block_pos_pack() {
    for p in [
        BlockPos::new(0, 0, 0),
        BlockPos::new(-1, -1, -1),
        BlockPos::new(33554431, 2047, -33554432),
        BlockPos::new(-33554432, -2048, 33554431),
        BlockPos::new(100, 64, -100),
    ] {
        assert_eq!(BlockPos::unpack(p.pack()), p);
    }
    // vanilla layout: x<<38 | z<<12 | y
    assert_eq!(BlockPos::new(1, 2, 3).pack(), (1 << 38) | (3 << 12) | 2);
}

#[test]
fn chunk_pos_pack() {
    for p in [
        ChunkPos::new(0, 0),
        ChunkPos::new(-1, 5),
        ChunkPos::new(i32::MIN, i32::MAX),
    ] {
        assert_eq!(ChunkPos::unpack(p.pack()), p);
    }
    assert_eq!(ChunkPos::new(1, 2).pack(), 1 | (2 << 32));
}

#[test]
fn bitset() {
    let mut b = BitSet::new();
    assert_eq!(b.to_bytes(), Vec::<u8>::new());
    b.set(0);
    b.set(9);
    b.set(70);
    assert!(b.get(9) && !b.get(8) && b.get(70));
    assert_eq!(b.to_bytes()[..2], [0x01, 0x02]);
    assert_eq!(BitSet::from_bytes(&b.to_bytes()), b);
    assert_eq!(BitSet::from_longs(&b.to_longs()), b);
    assert_eq!(b.iter_ones().collect::<Vec<_>>(), vec![0, 9, 70]);
    let enc = b.encode_to_vec().unwrap();
    assert_eq!(BitSet::decode_exact(&enc).unwrap(), b);
}

#[test]
fn lists_and_options() {
    let mut b = Vec::new();
    b.put_varint(1_000_000);
    assert!(Reader::new(&b).list(10, |r| r.u8()).is_err());
    let mut b = Vec::new();
    b.put_varint(5);
    b.push(1);
    assert_eq!(Reader::new(&b).list(10, |r| r.u8()), Err(DecodeError::Eof));
    let some = Some(VarInt(300)).encode_to_vec().unwrap();
    assert_eq!(
        <Option<VarInt>>::decode_exact(&some).unwrap(),
        Some(VarInt(300))
    );
    assert_eq!(<Option<VarInt>>::decode_exact(&[0]).unwrap(), None);
}

#[test]
fn trailing_bytes_rejected() {
    assert_eq!(
        VarInt::decode_exact(&[1, 2]),
        Err(DecodeError::TrailingBytes(1))
    );
}

#[test]
fn component_forms() {
    let c = Component::text("hello");
    assert_eq!(c.to_nbt(), composter_nbt::Tag::String("hello".into()));
    assert_eq!(c.to_json_string(), "\"hello\"");
    let mut styled = Component::colored("red", "red");
    styled.bold = Some(true);
    styled.extra.push(Component::text("!"));
    assert_eq!(styled.plain_text(), "red!");
    assert_eq!(Component::from_nbt(&styled.to_nbt()), styled);
    assert_eq!(Component::from_json(&styled.to_json()), styled);
    let enc = styled.encode_to_vec().unwrap();
    assert_eq!(Component::decode_exact(&enc).unwrap(), styled);
}

#[test]
fn uuid_roundtrip() {
    let u = Uuid::from_u128(0x0123456789abcdef_fedcba9876543210);
    let b = u.encode_to_vec().unwrap();
    assert_eq!(b[0], 0x01);
    assert_eq!(Uuid::decode_exact(&b).unwrap(), u);
}
