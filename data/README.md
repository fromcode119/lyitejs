# lyite-icu.dat

Files of ICU 78.3's data package, exactly as Node 22.23 carries them, in the container `src/logic/icu_data.rs` describes:

- collation: `coll/ucadata.icu`, `coll/res_index.res` and `coll/<locale>.res` (177 files);
- unit names: `unit/pool.res`, `unit/res_index.res` and `unit/<locale>.res` (535 files);
- text boundaries: `brkitr/` without the line and title rules — the grapheme, word and sentence rules
  (`char.brk`, `word.brk`, `word_POSIX.brk`, `sent.brk`, `sent_el.brk`), the dictionaries of Chinese and Japanese,
  Thai, Lao, Khmer and Burmese (`*.dict`) and the bundles that choose them (26 files).

9,727,408 bytes, FNV-1a 64 `0x43d358442c9b59b6` (`HASH` in `src/logic/icu_data.rs`). Made with
`build_dat.py <icudt78l.dat> lyite-icu.dat coll unit brkitr -brkitr/line -brkitr/title`.

lyite reads it from `LYITE_ICU_DATA` when that is set, otherwise from beside its binary (`<dir>/lyite-icu.dat`), otherwise from `<dir>/../data/lyite-icu.dat`.

The data is ICU's and CLDR's, under the Unicode License v3 (https://www.unicode.org/license.txt).
