# 9. A real example: zlib

Rattle's repository has a complete zlib among its examples: a compressor and a decompressor, with a proof that one undoes the other. This chapter uses it from the den, and then tells how it got there.

## Use it

```console
$ rat new squeeze --bin
Made squeeze. Try: cd squeeze && rat run
$ cd squeeze
$ rat add zlib
+ zlib 0.1.0
+ zlib_blocks 0.1.0
+ zlib_bytes 0.1.0
+ zlib_checksum 0.1.0
+ zlib_codec 0.1.0
+ zlib_common 0.1.0
+ zlib_deflate 0.1.0
+ zlib_format 0.1.0
+ zlib_inflate 0.1.0
+ zlib_lemmas 0.1.0
$ rat tree
squeeze 0.1.0
└─ zlib 0.1.0
   ├─ zlib_bytes 0.1.0
   │  ├─ zlib_format 0.1.0
   │  └─ zlib_lemmas 0.1.0
   │     └─ zlib_format 0.1.0
   ├─ zlib_checksum 0.1.0
   │  ├─ zlib_format 0.1.0
   │  └─ zlib_lemmas 0.1.0  (above)
   ├─ zlib_codec 0.1.0
   │  ├─ zlib_common 0.1.0
   │  │  ├─ zlib_bytes 0.1.0  (above)
   │  │  ├─ zlib_format 0.1.0
   │  │  └─ zlib_lemmas 0.1.0  (above)
   │  ├─ zlib_deflate 0.1.0
   │  │  ├─ zlib_blocks 0.1.0
   │  │  │  ├─ zlib_bytes 0.1.0  (above)
   │  │  │  ├─ zlib_common 0.1.0  (above)
   │  │  │  ├─ zlib_format 0.1.0
   │  │  │  └─ zlib_lemmas 0.1.0  (above)
   │  │  ├─ zlib_bytes 0.1.0  (above)
   │  │  ├─ zlib_common 0.1.0  (above)
   │  │  └─ zlib_lemmas 0.1.0  (above)
   │  └─ zlib_inflate 0.1.0
   │     ├─ zlib_bytes 0.1.0  (above)
   │     ├─ zlib_common 0.1.0  (above)
   │     ├─ zlib_format 0.1.0
   │     └─ zlib_lemmas 0.1.0  (above)
   ├─ zlib_common 0.1.0  (above)
   ├─ zlib_format 0.1.0
   └─ zlib_lemmas 0.1.0  (above)
```

You asked for one package and got ten. None of them asks for a grant: they do no IO, call no C, assume no axioms, and are all proved.

```rattle src/main.rt
#[unconfined]
fn main() {
    let text = b"scales scales scales scales scales scales";

    let mut small = Vec::zeroed(zlib::compress_bound(text.len()));
    let n = zlib::compress(text, 6, &mut small);

    let mut back = Vec::zeroed(text.len());
    let same = match zlib::decompress(&small[..n], &mut back) {
        Ok(m) => m == text.len() && back[..] == text[..],
        Err(_) => false,
    };
    println!("{} bytes, then {}, and back: {}", text.len(), n, same);
}
```

```console
$ rat run
41 bytes, then 17, and back: true
```

For speed, add `--release` to `rat run` or `rat build`. It takes a little longer to compile, and optimizes your program and all that it uses as one. Measure only programs built that way: in our try with 2 MB of text, zlib decompressed more than twice as fast as without it.

If you have measured what your program does most, Rattle can use that too. Put its profile beside rat.toml, with `profile = "FILE"` in `[package]`, and release builds follow it. rat has no command that makes such a file.

The 6 is the level, from 0 for none to 10 for the smallest result.

The program checks that it got its text back. That is a habit from other languages: the contract of `zlib` already says so, for every text and level.

## What is proved

`zlib_format` has a small decoder that is written to be read, and not to be fast. It says what a zlib stream means. The contracts of the others refer to it:

```rattle
pub fn compress(data: &[u8], level: u8, out: &mut [u8]) -> usize
    requires { twin.stored_size (length data.now) ≤ length out.old }
    ensures decodes { twin.decode (take result out.new) ≡ Some data.now }
```

`twin` is the small decoder. So: if there is enough room, then what `compress` wrote decodes to the data that went in. That holds for all data and every level.

```rattle
pub fn decompress(stream: &[u8], out: &mut [u8]) -> Result<usize, Error>
    ensures {
        elim result [
          | Ok n ↦ (n ≤ length out.new) × (twin.decode stream.now ≡ Some (take n out.new))
          | Err Error.Invalid ↦ twin.decode stream.now ≡ None
          | Err Error.TooSmall ↦ (all : List ℕ) → twin.decode stream.now ≡ Some all → length out.new < length all
        ]
    }
```

And the fast decompressor agrees with the small one in each case. If it says `Ok`, it wrote the same data. If it calls a stream invalid, the small one can't read that either. If it says that the room is too small, it is.

The crate is also `#![total]`, so neither can panic or run forever, whatever bytes you give them.

So to trust the whole, you read the small decoder and the contracts, and not the thousands of lines of code and proofs behind the fast ones. What you can't get from the proof is that the small decoder is what the rest of the world calls zlib. For that there is a test. With 20 inputs, the usual zlib library read what this one had written, and this one read what the usual one had written at levels 0, 1, 6 and 9. It also refused each stream that we had damaged.

That is the division of labor from [chapter 3](3-tests-and-proofs.md), at full size. Proofs cover all inputs. A test connects the contract to the world.

## How it became ten packages

In Rattle's repository this is one example, built by Bazel, with a crate for each part. For the den it needed:

1. **Names of its own.** A crate called `format` or `bytes` is fine inside one repository. In a den the name is taken for everybody, so they became `zlib_format`, `zlib_bytes` and so on.
2. **A `rat.toml` for each**, with what it uses. All sit in one workspace while you work on them, so `rat prove` checks them together. That took under three minutes on a large Mac.
3. **Its licenses.** Each package has the license of Rattle. The checksum also has those of `adler2`, where its code comes from. Each file that changed says that it did, and a notice says that this isn't a release by Rattle's authors.
4. **A decision about size.** One package would be simpler to look at. Ten let somebody use the checksum alone, or replace one part and prove only that again.

```console
$ rat info zlib_checksum | head -3
zlib_checksum: The Adler-32 checksum, for zlib. From Rattle's examples, repackaged for rat
  licence Apache-2.0  https://github.com/anthropics/rattle
  0.1.0  2026-12-23  proved by the publisher
```

## Where to go from here

- [den.rattle.fast](https://den.rattle.fast) has the packages and crates.
- [The Rattle Guide](https://firstpair.org/rattle-guide/) is about the language and its proofs.
- `rat help` lists every command, and `rat help COMMAND` its options.
- [DESIGN.md](https://github.com/querygraph/rat/blob/main/DESIGN.md) says why rat works as it does, and what it can't do.
- Something wrong or missing? [Open an issue](https://github.com/querygraph/rat/issues).
