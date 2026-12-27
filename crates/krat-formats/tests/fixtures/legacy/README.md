# Legacy archive fixtures

These fixtures are copied from the `unarc-rs` 0.8.1 test suite
(`/tmp/krat-ref/unarc-rs-0.8.1/tests/`) and are used by
`tests/legacy_formats.rs`. `unarc-rs` is distributed under the MIT OR
Apache-2.0 license; the fixtures are test data from that project.

| File | Format | Notes |
| --- | --- | --- |
| `stored.arj` | ARJ | Stored (`Stored`) entry containing the project LICENSE |
| `method1.arj` | ARJ | ARJ method 1 (`CompressedMost`) |
| `store.zoo` | ZOO | ZOO 2.10 stored entry (`license`, lowercase name) |
| `store.arc` | ARC | Stored (`Unpacked(2)`) entry |
| `crunch.arc` | ARC | Crunched method 8 (`Crunched(8)`) |
| `license.pak` | PAK | PAK (ARC container) Distilled method 11 |
| `license_none.cab` | CAB | CAB stored entry |
| `license_mszip.cab` | CAB | CAB MSZIP entry |
| `lh0_stored.lzh` | LHA/LZH | Generated stored `-lh0-` fixture |

## `lh0_stored.lzh`

This file is generated (not copied) so it has a correct LHA level-0 header and
CRC-16. The generator layout is:

```
header[0]   header length (excludes the two length/checksum bytes)
header[1]   wrapping checksum of header[2..]
header[2..7]   "-lh0-"
header[7..11]  compressed size (LE u32)
header[11..15] original size (LE u32)
header[15..19] DOS modification time (LE u32)
header[19]     MS-DOS attributes (0x20)
header[20]     LHA header level (0)
header[21]     filename length
header[22..]   filename
header[22+n..] file CRC-16 (LE u16)
...        file data
0x00           end-of-archive marker
```

The archive contains `hello.txt` and `docs/notes.txt`, both stored with
`-lh0-`. The CRC-16 uses the reflected polynomial 0xA001 with initial value 0.