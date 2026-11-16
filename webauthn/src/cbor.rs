pub const DEPTH_MAX: usize = 4;
pub const ITEMS_MAX: u64 = 16;

pub const UNSIGNED: u8 = 0;
pub const NEGATIVE: u8 = 1;
pub const BYTES: u8 = 2;
pub const TEXT: u8 = 3;
pub const ARRAY: u8 = 4;
pub const MAP: u8 = 5;
pub const SIMPLE: u8 = 7;

pub const FALSE: u64 = 20;
pub const TRUE: u64 = 21;

pub const INLINE_MAX: u8 = 23;
pub const ONE_BYTE: u8 = 24;
pub const TWO_BYTES: u8 = 25;
pub const FOUR_BYTES: u8 = 26;
pub const EIGHT_BYTES: u8 = 27;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed;

pub struct Reader<'bytes> {
    bytes: &'bytes [u8],
    position: usize,
}

impl<'bytes> Reader<'bytes> {
    #[must_use]
    pub const fn new(bytes: &'bytes [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    #[must_use]
    pub const fn position(&self) -> usize {
        self.position
    }

    #[must_use]
    pub const fn finished(&self) -> bool {
        self.position == self.bytes.len()
    }

    #[must_use]
    pub fn since(&self, start: usize) -> &'bytes [u8] {
        assert!(start <= self.position, "{start}: a position already read");
        &self.bytes[start..self.position]
    }

    pub fn take(&mut self, length: usize) -> Result<&'bytes [u8], Malformed> {
        let end = self.position.checked_add(length).ok_or(Malformed)?;
        let taken = self.bytes.get(self.position..end).ok_or(Malformed)?;
        self.position = end;
        assert!(self.position <= self.bytes.len());
        Ok(taken)
    }

    pub fn take_array<const LENGTH: usize>(&mut self) -> Result<[u8; LENGTH], Malformed> {
        let taken = self.take(LENGTH)?;
        Ok(<[u8; LENGTH]>::try_from(taken).unwrap_or_else(|_| unreachable!("{LENGTH} bytes")))
    }

    fn head(&mut self) -> Result<(u8, u64), Malformed> {
        let [initial] = self.take_array::<1>()?;
        let major = initial >> 5;
        let additional = initial & 0x1f;
        let (argument, shorter_head_max) = match additional {
            0..=INLINE_MAX => return Ok((major, u64::from(additional))),
            ONE_BYTE => (u64::from(u8::from_be_bytes(self.take_array()?)), u64::from(INLINE_MAX)),
            TWO_BYTES => (u64::from(u16::from_be_bytes(self.take_array()?)), u64::from(u8::MAX)),
            FOUR_BYTES => (u64::from(u32::from_be_bytes(self.take_array()?)), u64::from(u16::MAX)),
            EIGHT_BYTES => (u64::from_be_bytes(self.take_array()?), u64::from(u32::MAX)),
            _ => return Err(Malformed),
        };
        if argument <= shorter_head_max {
            return Err(Malformed);
        }
        Ok((major, argument))
    }

    fn argument_of(&mut self, major: u8) -> Result<u64, Malformed> {
        let (read, argument) = self.head()?;
        if read != major {
            return Err(Malformed);
        }
        Ok(argument)
    }

    fn length_of(&mut self, major: u8) -> Result<usize, Malformed> {
        let argument = self.argument_of(major)?;
        usize::try_from(argument).map_err(|_| Malformed)
    }

    pub fn integer(&mut self) -> Result<i64, Malformed> {
        let (major, argument) = self.head()?;
        let value = i64::try_from(argument).map_err(|_| Malformed)?;
        assert!(value >= 0, "{value}: a head's argument is unsigned, so -1 - value can't overflow");
        match major {
            UNSIGNED => Ok(value),
            NEGATIVE => Ok(-1 - value),
            _ => Err(Malformed),
        }
    }

    pub fn bytes(&mut self) -> Result<&'bytes [u8], Malformed> {
        let length = self.length_of(BYTES)?;
        self.take(length)
    }

    pub fn text(&mut self) -> Result<&'bytes str, Malformed> {
        let length = self.length_of(TEXT)?;
        std::str::from_utf8(self.take(length)?).map_err(|_| Malformed)
    }

    pub fn map_count(&mut self) -> Result<u64, Malformed> {
        let count = self.argument_of(MAP)?;
        if count > ITEMS_MAX {
            return Err(Malformed);
        }
        Ok(count)
    }

    pub fn skip(&mut self, depth: usize) -> Result<(), Malformed> {
        if depth > DEPTH_MAX {
            return Err(Malformed);
        }
        let mut pending = [0_u64; DEPTH_MAX + 1];
        let mut level = depth;
        pending[level] = 1;
        let heads_max = self.bytes[self.position..].len();
        for _ in 0..heads_max {
            let before = self.position;
            let items = self.skip_head()?;
            assert!(
                self.position > before,
                "a head takes a byte at least, so heads_max bounds them"
            );
            assert!(items <= 2 * ITEMS_MAX);
            assert!(pending[level] > 0);
            pending[level] -= 1;
            if items > 0 {
                if level < DEPTH_MAX {
                    level += 1;
                    pending[level] = items;
                } else {
                    return Err(Malformed);
                }
            }
            for _ in 0..=DEPTH_MAX {
                if pending[level] > 0 {
                    break;
                }
                if level == depth {
                    return Ok(());
                }
                level -= 1;
            }
            assert!(pending[level] > 0, "{level}: each level below the first was climbed");
        }
        assert!(self.finished(), "heads_max heads took a byte each");
        Err(Malformed)
    }

    fn skip_head(&mut self) -> Result<u64, Malformed> {
        let (major, argument) = self.head()?;
        match major {
            UNSIGNED => Ok(0),
            NEGATIVE => {
                i64::try_from(argument).map_err(|_| Malformed)?;
                Ok(0)
            },
            BYTES => {
                self.take(usize::try_from(argument).map_err(|_| Malformed)?)?;
                Ok(0)
            },
            TEXT => {
                let length = usize::try_from(argument).map_err(|_| Malformed)?;
                std::str::from_utf8(self.take(length)?).map_err(|_| Malformed)?;
                Ok(0)
            },
            ARRAY | MAP if argument > ITEMS_MAX => Err(Malformed),
            ARRAY => Ok(argument),
            MAP => Ok(2 * argument),
            SIMPLE if argument == FALSE || argument == TRUE => Ok(0),
            _ => Err(Malformed),
        }
    }
}

#[cfg(test)]
mod tests {
    fn reader(bytes: &[u8]) -> crate::cbor::Reader<'_> {
        crate::cbor::Reader::new(bytes)
    }

    fn encoded(write: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let mut out = Vec::new();
        write(&mut out);
        out
    }

    #[test]
    fn an_integer_reads_from_rfc_8949_s_examples_in_their_shortest_form() {
        let examples: [(&[u8], i64); 12] = [
            (&[0x00], 0),
            (&[0x17], 23),
            (&[0x18, 0x18], 24),
            (&[0x18, 0xff], 255),
            (&[0x19, 0x01, 0x00], 256),
            (&[0x1a, 0x00, 0x01, 0x00, 0x00], 65_536),
            (&[0x1b, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00], 4_294_967_296),
            (&[0x20], -1),
            (&[0x37], -24),
            (&[0x38, 0x18], -25),
            (&[0x1b, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff], i64::MAX),
            (&[0x3b, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff], i64::MIN),
        ];
        for (bytes, expected) in examples {
            let mut read = reader(bytes);

            assert_eq!(read.integer(), Ok(expected), "{bytes:02x?}");
            assert!(read.finished(), "{bytes:02x?}");
        }
    }

    #[test]
    fn an_integer_written_by_the_testing_encoder_reads_back_in_as_few_bytes_as_it_needs() {
        let examples: [(i64, usize); 18] = [
            (0, 1),
            (23, 1),
            (24, 2),
            (255, 2),
            (256, 3),
            (65_535, 3),
            (65_536, 5),
            (4_294_967_295, 5),
            (4_294_967_296, 9),
            (i64::MAX, 9),
            (-1, 1),
            (-24, 1),
            (-25, 2),
            (-256, 2),
            (-257, 3),
            (-65_537, 5),
            (-4_294_967_297, 9),
            (i64::MIN, 9),
        ];
        for (value, length) in examples {
            let bytes = encoded(|out| crate::testing::cbor::integer(out, value));
            let mut read = reader(&bytes);

            assert_eq!(read.integer(), Ok(value), "{value}");
            assert!(read.finished(), "{value}");
            assert_eq!(bytes.len(), length, "{value}");
        }
    }

    #[test]
    fn a_head_longer_than_its_argument_needs_is_refused() {
        let longer: [&[u8]; 8] = [
            &[0x18, 0x17],
            &[0x19, 0x00, 0xff],
            &[0x1a, 0x00, 0x00, 0xff, 0xff],
            &[0x1b, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff],
            &[0x38, 0x00],
            &[0x58, 0x01, 0xaa],
            &[0x78, 0x00],
            &[0xb8, 0x00],
        ];
        for bytes in longer {
            assert_eq!(reader(bytes).skip(0), Err(crate::cbor::Malformed), "{bytes:02x?}");
        }
    }

    #[test]
    fn an_integer_beyond_i64_or_of_another_kind_is_refused() {
        let refused: [&[u8]; 5] = [
            &[0x1b, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            &[0x3b, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            &[0x40],
            &[0xf5],
            &[0x19, 0x01],
        ];
        for bytes in refused {
            assert_eq!(reader(bytes).integer(), Err(crate::cbor::Malformed), "{bytes:02x?}");
        }
        assert_eq!(
            reader(&[0x3b, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]).skip(0),
            Err(crate::cbor::Malformed)
        );
    }

    #[test]
    fn indefinite_lengths_tags_floats_and_reserved_heads_are_refused() {
        let refused: [&[u8]; 11] = [
            &[0x5f, 0x41, 0x00, 0xff],
            &[0x7f, 0x61, 0x61, 0xff],
            &[0x9f, 0xff],
            &[0xbf, 0xff],
            &[0xc0, 0x00],
            &[0xd8, 0x20, 0x00],
            &[0xf6],
            &[0xf9, 0x3c, 0x00],
            &[0xfa, 0x47, 0xc3, 0x50, 0x00],
            &[0x1c],
            &[0x1f],
        ];
        for bytes in refused {
            assert_eq!(reader(bytes).skip(0), Err(crate::cbor::Malformed), "{bytes:02x?}");
        }
    }

    #[test]
    fn bytes_and_text_read_their_length_and_text_is_utf8() {
        let mut read = reader(&[0x43, 0x01, 0x02, 0x03, 0x62, 0xc3, 0xa9]);
        assert_eq!(read.bytes(), Ok(&[1_u8, 2, 3][..]));
        assert_eq!(read.text(), Ok("é"));
        assert!(read.finished());

        assert_eq!(reader(&[0x62, 0xc3, 0x28]).text(), Err(crate::cbor::Malformed));
        assert_eq!(reader(&[0x62, 0xc3, 0x28]).skip(0), Err(crate::cbor::Malformed));
        assert_eq!(reader(&[0x43, 0x01, 0x02]).bytes(), Err(crate::cbor::Malformed));
        assert_eq!(reader(&[0x43, 0x01, 0x02]).skip(0), Err(crate::cbor::Malformed));
        assert_eq!(reader(&[0x63, 0x61]).text(), Err(crate::cbor::Malformed));
        assert_eq!(reader(&[0x41, 0x00]).text(), Err(crate::cbor::Malformed));
        assert_eq!(reader(&[0x61, 0x61]).bytes(), Err(crate::cbor::Malformed));
        assert_eq!(reader(&[]).bytes(), Err(crate::cbor::Malformed));
        let huge = [0x5b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
        assert_eq!(reader(&huge).bytes(), Err(crate::cbor::Malformed));
        assert_eq!(reader(&huge).skip(0), Err(crate::cbor::Malformed));
    }

    #[test]
    fn a_map_holds_at_most_16_entries() {
        let sixteen = encoded(|out| {
            crate::testing::cbor::map(out, 16);
            for key in 0..16 {
                crate::testing::cbor::integer(out, key);
                crate::testing::cbor::integer(out, key);
            }
        });
        assert_eq!(reader(&sixteen).map_count(), Ok(16));
        assert_eq!(reader(&sixteen).skip(0), Ok(()));
        let seventeen = encoded(|out| crate::testing::cbor::map(out, 17));
        assert_eq!(reader(&seventeen).map_count(), Err(crate::cbor::Malformed));
        assert_eq!(reader(&seventeen).skip(0), Err(crate::cbor::Malformed));
        assert_eq!(reader(&[0x80]).map_count(), Err(crate::cbor::Malformed));
    }

    #[test]
    fn an_array_holds_at_most_16_items() {
        let sixteen = encoded(|out| {
            crate::testing::cbor::head(out, crate::cbor::ARRAY, 16);
            for item in 0..16 {
                crate::testing::cbor::integer(out, item);
            }
        });
        let mut read = reader(&sixteen);
        assert_eq!(read.skip(0), Ok(()));
        assert!(read.finished());
        let seventeen = encoded(|out| {
            crate::testing::cbor::head(out, crate::cbor::ARRAY, 17);
            for item in 0..17 {
                crate::testing::cbor::integer(out, item);
            }
        });
        assert_eq!(reader(&seventeen).skip(0), Err(crate::cbor::Malformed));
        let huge = [0xbb, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
        assert_eq!(reader(&huge).skip(0), Err(crate::cbor::Malformed));
    }

    #[test]
    fn a_value_nests_at_most_four_deep_below_the_one_skipped() {
        let nested = |depth: usize| {
            encoded(|out| {
                for _ in 0..depth {
                    crate::testing::cbor::head(out, crate::cbor::ARRAY, 1);
                }
                crate::testing::cbor::integer(out, 0);
            })
        };
        let four_deep = nested(4);
        let mut four = reader(&four_deep);
        assert_eq!(four.skip(0), Ok(()));
        assert!(four.finished());
        assert_eq!(reader(&nested(5)).skip(0), Err(crate::cbor::Malformed));
        assert_eq!(reader(&nested(4)).skip(1), Err(crate::cbor::Malformed));
    }

    #[test]
    fn a_skip_starts_at_most_four_deep() {
        let mut deepest = reader(&[0x00]);
        assert_eq!(deepest.skip(crate::cbor::DEPTH_MAX), Ok(()));
        assert!(deepest.finished());
        assert_eq!(reader(&[0x00]).skip(crate::cbor::DEPTH_MAX + 1), Err(crate::cbor::Malformed));
    }

    #[test]
    fn a_skip_passes_over_each_kind_it_reads_and_stops_after_it() {
        let value = encoded(|out| {
            crate::testing::cbor::map(out, 4);
            crate::testing::cbor::text(out, "credProtect");
            crate::testing::cbor::integer(out, 2);
            crate::testing::cbor::text(out, "hmac-secret");
            crate::testing::cbor::head(out, crate::cbor::SIMPLE, crate::cbor::TRUE);
            crate::testing::cbor::text(out, "a");
            crate::testing::cbor::head(out, crate::cbor::SIMPLE, crate::cbor::FALSE);
            crate::testing::cbor::integer(out, -5);
            crate::testing::cbor::bytes(out, &[1, 2]);
            out.push(0x00);
        });
        let mut read = reader(&value);

        assert_eq!(read.skip(0), Ok(()));

        assert_eq!(read.position(), value.len() - 1);
        assert_eq!(read.integer(), Ok(0));
        assert!(read.finished());
    }

    #[test]
    fn a_skip_climbs_out_of_a_nested_value_and_reads_the_items_after_it() {
        let value = encoded(|out| {
            crate::testing::cbor::head(out, crate::cbor::ARRAY, 2);
            crate::testing::cbor::head(out, crate::cbor::ARRAY, 1);
            crate::testing::cbor::map(out, 1);
            crate::testing::cbor::integer(out, 1);
            crate::testing::cbor::integer(out, 2);
            crate::testing::cbor::integer(out, 3);
            out.push(0x00);
        });
        let mut read = reader(&value);

        assert_eq!(read.skip(0), Ok(()));

        assert_eq!(read.position(), value.len() - 1);
        assert_eq!(read.integer(), Ok(0));
        assert!(read.finished());
        assert_eq!(reader(&value[..value.len() - 2]).skip(0), Err(crate::cbor::Malformed));
    }

    #[test]
    fn a_take_past_the_end_is_refused_and_moves_nothing() {
        let mut read = reader(&[1, 2, 3]);
        assert_eq!(read.take(2), Ok(&[1_u8, 2][..]));
        assert_eq!(read.take(2), Err(crate::cbor::Malformed));
        assert_eq!(read.position(), 2);
        assert_eq!(read.take(usize::MAX), Err(crate::cbor::Malformed));
        assert_eq!(read.take_array::<1>(), Ok([3]));
        assert!(read.finished());
        assert_eq!(read.take(0), Ok(&[][..]));
    }
}
