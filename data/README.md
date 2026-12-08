# lyite-icu.dat

The collation files of ICU 78.3's data package (`coll/ucadata.icu`, `coll/res_index.res` and `coll/<locale>.res`, 177 files), exactly as Node 22.23 carries them, in the container `src/logic/icu_data.rs` describes. lyite reads it from `LYITE_ICU_DATA` when that is set, otherwise from beside its binary (`<dir>/lyite-icu.dat`), otherwise from `<dir>/../data/lyite-icu.dat`.

The data is ICU's and CLDR's, under the Unicode License v3 (https://www.unicode.org/license.txt).
