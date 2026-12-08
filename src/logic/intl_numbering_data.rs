//! The symbols and patterns of a numbering system other than a locale's own (`-u-nu-arab`, `numberingSystem`), from
//! the Unicode CLDR 48.0 (Unicode License v3) as ICU 78 answers it in Node 22. Regenerate rather than edit.
//!
//! How it was made, in that Node: every locale was formatted with every decimal numbering system and with `latn`,
//! and the systems whose output differs from `latn` beyond the digits were read back as the locale's own record is
//! (`intl_number_data::LOCALES`, fields from the symbols to the currency name patterns; the numbering system field
//! is left empty). A field of `tag@nu` is found on the locale's chain: `tag@nu` itself, then the locale's own record
//! where that locale's numbering system is `nu`, then the parent; then `@nu`, the value most languages take; then the
//! same lookup for `latn`. Only what that lookup would not find is stored.
#![allow(clippy::invisible_characters)]

pub static NUMBERING_LOCALES: &str = "\
@arab\t٫|٬|-|+|٪|NaN|∞\t\t#|؜-#\t#%؜|؜-#%؜\t# ¤|؜-# ¤\t# ¤|؜-# ¤\t# ¤|؜-# ¤\t# ¤|؜-# ¤\t٫|٬\tone=# N|؜-# N;other=# N|؜-# N\t\t\tاس\n\
@arabext\t٫|٬|-|+|٪|NaN|∞\t\t#|‎-‎#\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t\t\t٫|٬\tone=# N|‎-‎# N;other=# N|‎-‎# N\t\t\t×۱۰^\n\
af@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
agq@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
agq@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
ak@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
am@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
ar-BH@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-DJ@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-EG@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-ER@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-IL@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-IQ@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-JO@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-KM@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-KW@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-LB@latn\t,|.|-|+|%|ليس رقمًا|∞\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t,|.\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-MR@latn\t,|.|-|+|%|ليس رقمًا|∞\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t,|.\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-OM@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-PS@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-QA@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-SA@latn\t.|,|-|+|٪|ليس رقمًا|∞\t\t\t#%|‎-#%\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-SD@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-SO@latn\t.|,|-|+|٪|ليس رقمًا|∞\t\t\t#%|‎-#%\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-SS@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-SY@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-TD@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar-YE@latn\t\t\t\t\t\t\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\n\
ar@arab\t٫|٬|-|+|٪|ليس رقمًا|∞\t\t\t\t‏# ¤|؜-‏# ¤\t‏# ¤|؜-‏# ¤\t‏# ¤|؜-‏# ¤\t‏#¤|؜-‏#¤\t\tfew=# N|؜-# N;many=# N|؜-# N;one=# N|؜-# N;two=# N|؜-# N;zero=# N|؜-# N;other=# N|؜-# N\t\t\tأس\n\
ar@arabext\t٫|٬|-|+|٪|ليس رقمًا|∞\t\t\t\t‏# ¤|‏‎-‎# ¤\t‏# ¤|‏‎-‎# ¤\t\t\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;two=# N|‎-‎# N;zero=# N|‎-‎# N;other=# N|‎-‎# N\n\
ars@arabext\t٫|٬|-|+|٪|ليس رقمًا|∞\t\t\t\t‏# ¤|‏‎-‎# ¤\t‏# ¤|‏‎-‎# ¤\t\t\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;two=# N|‎-‎# N;zero=# N|‎-‎# N;other=# N|‎-‎# N\n\
ars@latn\t.|,|-|+|٪|ليس رقمًا|∞\t\t#|‎-#\t#%|‎-#%\t‏# ¤|‏‎-# ¤\t‏# ¤|‏‎-# ¤\t؜# ¤|(؜# ¤)\t؜# ¤|(؜# ¤)\t.|,\tfew=# N|‎-# N;many=# N|‎-# N;one=# N|‎-# N;two=# N|‎-# N;zero=# N|‎-# N;other=# N|‎-# N\t\t\tE\n\
as@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t\t\t#¤|؜-#¤\n\
as@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
asa@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
ast@arab\t\t\t#|‏-#\t#%|‏-#%\t# ¤|‏-# ¤\t# ¤|‏-# ¤\t# ¤|‏-# ¤\t# ¤|‏-# ¤\t\tone=# N|‏-# N;other=# N|‏-# N\n\
ast@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
az-Cyrl@arab\t٫|٬|-|+|٪|NaN|∞\t3,3|3,3|3,3|3,3|3,3|3,3|1\t#|؜-#\t#%؜|؜-#%؜\t# ¤|؜-# ¤\t# ¤|؜-# ¤\t# ¤|؜-# ¤\t# ¤|؜-# ¤\t٫|٬\tone=# N|؜-# N;other=# N|؜-# N\n\
az-Cyrl@arabext\t٫|٬|-|+|٪|NaN|∞\t3,3|3,3|3,3|3,3|3,3|3,3|1\t#|‎-‎#\t#%|‎-‎#%\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t٫|٬\tone=# N|‎-‎# N;other=# N|‎-‎# N\n\
az@arab\t٫|,|-|+|٪|NaN|∞\t0,0|3,3|3,3|3,3|3,3|3,3|1\tstandart onluq kəsr#|-standart onluq kəsr#\t#%|-#%\t# ¤|-# ¤\t# ¤|-# ¤\t# ¤|-# ¤\t# ¤|-# ¤\t٫|,\tone=standart onluq kəsr# N|-standart onluq kəsr# N;other=standart onluq kəsr# N|-standart onluq kəsr# N\n\
az@arabext\t,|٬|-|+|~|NaN|∞\t0,0|3,3|3,3|3,3|3,3|3,3|1\tstandart onluq kəsr#|-standart onluq kəsr#\t#%|-#%\t# ¤|-# ¤\t# ¤|-# ¤\t\t\t,|٬\tone=standart onluq kəsr# N|-standart onluq kəsr# N;other=standart onluq kəsr# N|-standart onluq kəsr# N\n\
ba@adlm\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@ahom\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@bali\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@beng\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@bhks\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@brah\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@cakm\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@cham\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@deva\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@diak\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@fullwide\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@gara\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@gong\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@gonm\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@gujr\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@gukh\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@guru\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@hanidec\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@hmng\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@hmnp\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@java\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@kali\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@kawi\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@khmr\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@knda\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@krai\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@lana\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@lanatham\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@laoo\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@lepc\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@limb\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@mathbold\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@mathdbl\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@mathmono\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@mathsanb\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@mathsans\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@mlym\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@modi\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@mong\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@mroo\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@mtei\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@mymr\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@mymrepka\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@mymrpao\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@mymrshan\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@mymrtlng\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@nagm\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@newa\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@nkoo\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@olck\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@onao\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@orya\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@osma\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@outlined\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@rohg\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@saur\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@segment\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@shrd\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@sind\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@sinh\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@sora\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@sund\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@sunu\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@takr\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@talu\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@tamldec\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@telu\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@thai\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@tibt\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@tirh\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@tnsa\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@vaii\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@wara\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
ba@wcho\t\t\t\t\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
bas@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
be@arab\t\t\t\t\t\t\t\t\t\tfew=# N|؜-# N;many=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
be@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
bem@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
bez@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
bez@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
bg@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
bgc@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
bho@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
bho@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
blo@arab\t\t3,3|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t\t\t\t\tone=N #|N ؜-#;zero=N #|N ؜-#;other=N #|N ؜-#\n\
blo@arabext\t\t\t\t% #|% ‎-‎#\t¤ #|¤ ‎-‎#\t¤ #|¤ ‎-‎#\t¤ #|¤ ‎-‎#\t¤ #|¤ ‎-‎#\t\tone=N #|N ‎-‎#;zero=N #|N ‎-‎#;other=N #|N ‎-‎#\n\
bm@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tother=# N|؜-# N\n\
bm@arabext\t\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
bn-IN@arabext\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
bn@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
bn@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
bn@latn\t\t3,2|3,2|3,2|3,2|3,2|3,2|1\n\
bo@arab\t\t\t\t\t\t\t\t\t\tother=# N|؜-# N\n\
bo@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t\tother=# N|‎-‎# N\n\
bo@tibt\t.|,|-|+|%|ཨང་མེན་|∞\n\
br@arab\t\t\t\t# %؜|؜-# %؜\t\t\t\t\t\tfew=# N|؜-# N;many=# N|؜-# N;one=# N|؜-# N;two=# N|؜-# N;other=# N|؜-# N\n\
br@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\t\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;two=# N|‎-‎# N;other=# N|‎-‎# N\n\
brx@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t\t\t#¤|؜-#¤\n\
brx@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
bs-Cyrl@adlm\t\t\t\t#%|-#%\n\
bs-Cyrl@arabext\t\t\t\t#%|‎-‎#%\n\
bs-Cyrl@bali\t\t\t\t#%|-#%\n\
bs-Cyrl@beng\t\t\t\t#%|-#%\n\
bs-Cyrl@brah\t\t\t\t#%|-#%\n\
bs-Cyrl@cakm\t\t\t\t#%|-#%\n\
bs-Cyrl@cham\t\t\t\t#%|-#%\n\
bs-Cyrl@deva\t\t\t\t#%|-#%\n\
bs-Cyrl@fullwide\t\t\t\t#%|-#%\n\
bs-Cyrl@gong\t\t\t\t#%|-#%\n\
bs-Cyrl@gonm\t\t\t\t#%|-#%\n\
bs-Cyrl@gujr\t\t\t\t#%|-#%\n\
bs-Cyrl@guru\t\t\t\t#%|-#%\n\
bs-Cyrl@hanidec\t\t\t\t#%|-#%\n\
bs-Cyrl@java\t\t\t\t#%|-#%\n\
bs-Cyrl@kali\t\t\t\t#%|-#%\n\
bs-Cyrl@khmr\t\t\t\t#%|-#%\n\
bs-Cyrl@knda\t\t\t\t#%|-#%\n\
bs-Cyrl@lana\t\t\t\t#%|-#%\n\
bs-Cyrl@lanatham\t\t\t\t#%|-#%\n\
bs-Cyrl@laoo\t\t\t\t#%|-#%\n\
bs-Cyrl@lepc\t\t\t\t#%|-#%\n\
bs-Cyrl@limb\t\t\t\t#%|-#%\n\
bs-Cyrl@mlym\t\t\t\t#%|-#%\n\
bs-Cyrl@mong\t\t\t\t#%|-#%\n\
bs-Cyrl@mtei\t\t\t\t#%|-#%\n\
bs-Cyrl@mymr\t\t\t\t#%|-#%\n\
bs-Cyrl@mymrshan\t\t\t\t#%|-#%\n\
bs-Cyrl@nkoo\t\t\t\t#%|-#%\n\
bs-Cyrl@olck\t\t\t\t#%|-#%\n\
bs-Cyrl@orya\t\t\t\t#%|-#%\n\
bs-Cyrl@osma\t\t\t\t#%|-#%\n\
bs-Cyrl@rohg\t\t\t\t#%|-#%\n\
bs-Cyrl@saur\t\t\t\t#%|-#%\n\
bs-Cyrl@shrd\t\t\t\t#%|-#%\n\
bs-Cyrl@sora\t\t\t\t#%|-#%\n\
bs-Cyrl@sund\t\t\t\t#%|-#%\n\
bs-Cyrl@takr\t\t\t\t#%|-#%\n\
bs-Cyrl@talu\t\t\t\t#%|-#%\n\
bs-Cyrl@tamldec\t\t\t\t#%|-#%\n\
bs-Cyrl@telu\t\t\t\t#%|-#%\n\
bs-Cyrl@thai\t\t\t\t#%|-#%\n\
bs-Cyrl@tibt\t\t\t\t#%|-#%\n\
bs-Cyrl@vaii\t\t\t\t#%|-#%\n\
bs@adlm\t\t\t\t# %|-# %\n\
bs@arab\t\t\t\t\t\t\t\t\t\tfew=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
bs@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tfew=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
bs@bali\t\t\t\t# %|-# %\n\
bs@beng\t\t\t\t# %|-# %\n\
bs@brah\t\t\t\t# %|-# %\n\
bs@cakm\t\t\t\t# %|-# %\n\
bs@cham\t\t\t\t# %|-# %\n\
bs@deva\t\t\t\t# %|-# %\n\
bs@fullwide\t\t\t\t# %|-# %\n\
bs@gong\t\t\t\t# %|-# %\n\
bs@gonm\t\t\t\t# %|-# %\n\
bs@gujr\t\t\t\t# %|-# %\n\
bs@guru\t\t\t\t# %|-# %\n\
bs@hanidec\t\t\t\t# %|-# %\n\
bs@java\t\t\t\t# %|-# %\n\
bs@kali\t\t\t\t# %|-# %\n\
bs@khmr\t\t\t\t# %|-# %\n\
bs@knda\t\t\t\t# %|-# %\n\
bs@lana\t\t\t\t# %|-# %\n\
bs@lanatham\t\t\t\t# %|-# %\n\
bs@laoo\t\t\t\t# %|-# %\n\
bs@lepc\t\t\t\t# %|-# %\n\
bs@limb\t\t\t\t# %|-# %\n\
bs@mlym\t\t\t\t# %|-# %\n\
bs@mong\t\t\t\t# %|-# %\n\
bs@mtei\t\t\t\t# %|-# %\n\
bs@mymr\t\t\t\t# %|-# %\n\
bs@mymrshan\t\t\t\t# %|-# %\n\
bs@nkoo\t\t\t\t# %|-# %\n\
bs@olck\t\t\t\t# %|-# %\n\
bs@orya\t\t\t\t# %|-# %\n\
bs@osma\t\t\t\t# %|-# %\n\
bs@rohg\t\t\t\t# %|-# %\n\
bs@saur\t\t\t\t# %|-# %\n\
bs@shrd\t\t\t\t# %|-# %\n\
bs@sora\t\t\t\t# %|-# %\n\
bs@sund\t\t\t\t# %|-# %\n\
bs@takr\t\t\t\t# %|-# %\n\
bs@talu\t\t\t\t# %|-# %\n\
bs@tamldec\t\t\t\t# %|-# %\n\
bs@telu\t\t\t\t# %|-# %\n\
bs@thai\t\t\t\t# %|-# %\n\
bs@tibt\t\t\t\t# %|-# %\n\
bs@vaii\t\t\t\t# %|-# %\n\
bua@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
ca@arab\t\t\t\t\t\t\t\t\t\tmany=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
ca@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\t\t\tmany=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
ccp@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
ccp@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
ccp@latn\t\t3,2|3,2|3,2|3,2|3,2|3,2|1\n\
ce@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
ceb@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tone=# N|؜-# N;other=N #|N ؜-#\n\
ceb@arabext\t\t\t\t\t\t\t\t\t\tone=# N|‎-‎# N;other=N #|N ‎-‎#\n\
cgg@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
cgg@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
chr@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
ckb@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
ckb@latn\t.|,|-|+|%|NaN|∞|‎|\t\t#|-#\t#%|-#%\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t.|,\tone=# N|-# N;other=# N|-# N\t\t\tE\n\
cs@arab\t\t\t\t\t\t\t\t\t\tfew=# N|؜-# N;many=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
cs@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
csw@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
cv@arab\t٫|٬|-|+|٪|хисеп мар|∞\t\t\t# %؜|؜-# %؜\t\t\t# ¤|(# ¤)\t# ¤|(# ¤)\t\tone=# N|؜-# N;zero=# N|؜-# N;other=# N|؜-# N\n\
cv@arabext\t٫|٬|-|+|٪|хисеп мар|∞\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\t\t\tone=# N|‎-‎# N;zero=# N|‎-‎# N;other=# N|‎-‎# N\n\
cy@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tfew=# N|؜-# N;many=# N|؜-# N;one=# N|؜-# N;two=# N|؜-# N;zero=# N|؜-# N;other=# N|؜-# N\n\
cy@arabext\t\t\t\t\t\t\t\t\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;two=# N|‎-‎# N;zero=# N|‎-‎# N;other=# N|‎-‎# N\n\
da@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
dav@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
de-AT@arab\t\t\t\t\t\t\t\t\t٫|.\n\
de-AT@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t٫|.\n\
de-CH@arabext\t\t\t\t#%|‎-‎#%\t¤ #|¤‎-‎#\t¤ #|¤‎-‎#\t¤ #|¤‎-‎#\t¤ #|¤‎-‎#\n\
de-LI@arabext\t\t\t\t#%|‎-‎#%\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
de@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
dje@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
dje@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
doi@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
doi@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
dsb@arab\t\t\t\t\t\t\t\t\t\tfew=# N|؜-# N;one=# N|؜-# N;two=# N|؜-# N;other=# N|؜-# N\n\
dsb@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tfew=# N|‎-‎# N;one=# N|‎-‎# N;two=# N|‎-‎# N;other=# N|‎-‎# N\n\
dua@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
dyo@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
dz@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tother=# N|؜-# N\n\
dz@arabext\t\t\t\t# %|‎-‎# %\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t\tother=# N|‎-‎# N\n\
dz@latn\t.|,|-|+|%|NaN|∞\n\
ebu@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
ee@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tone=# N|؜-# N;other=N #|N ؜-#\n\
ee@arabext\t\t\t\t\t\t\t\t\t\tone=# N|‎-‎# N;other=N #|N ‎-‎#\n\
el@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
en-150@arab\t\t\t\t\t\t# ¤|؜-# ¤\t\t# ¤|؜-# ¤\n\
en-150@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
en-AT@arab\t\t\t\t\t¤ #|؜-¤ #\t¤ #|؜-¤ #\t¤ #|؜-¤ #\t¤ #|؜-¤ #\t,|.\tone=¤ # N|؜-¤ # N;other=¤ # N|؜-¤ # N\n\
en-AT@arabext\t\t\t\t# %|‎-‎# %\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t,|.\tone=¤ # N|‎-‎¤ # N;other=¤ # N|‎-‎¤ # N\n\
en-BE@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t.|,\tone=¤# N|؜-¤# N;other=¤# N|؜-¤# N\n\
en-BE@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t.|,\tone=¤# N|‎-‎¤# N;other=¤# N|‎-‎¤# N\n\
en-CH@arab\t\t\t\t\t\t# ¤|؜-# ¤\t\t# ¤|؜-# ¤\n\
en-CH@arabext\t\t\t\t\t¤ #|¤‎-‎#\t¤ #|¤‎-‎#\t¤ #|¤‎-‎#\t¤ #|¤‎-‎#\n\
en-CZ@arab\t\t\t\t\t\t# ¤|؜-# ¤\t\t# ¤|؜-# ¤\n\
en-CZ@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
en-DE@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t.|,\tone=¤# N|؜-¤# N;other=¤# N|؜-¤# N\n\
en-DE@arabext\t\t\t\t# %|‎-‎# %\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t.|,\tone=¤# N|‎-‎¤# N;other=¤# N|‎-‎¤# N\n\
en-DK@arab\t\t\t\t\t\t# ¤|؜-# ¤\t\t# ¤|؜-# ¤\n\
en-DK@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
en-EE@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t.|,\tone=¤# N|؜-¤# N;other=¤# N|؜-¤# N\n\
en-EE@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t.|,\tone=¤# N|‎-‎¤# N;other=¤# N|‎-‎¤# N\n\
en-ES@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t.|,\tone=¤# N|؜-¤# N;other=¤# N|؜-¤# N\n\
en-ES@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t.|,\tone=¤# N|‎-‎¤# N;other=¤# N|‎-‎¤# N\n\
en-FI@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t.|,\tone=¤# N|؜-¤# N;other=¤# N|؜-¤# N\n\
en-FI@arabext\t\t\t\t# %|‎-‎# %\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t.|,\tone=¤# N|‎-‎¤# N;other=¤# N|‎-‎¤# N\n\
en-FR@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t.|,\tone=¤# N|؜-¤# N;other=¤# N|؜-¤# N\n\
en-FR@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t.|,\tone=¤# N|‎-‎¤# N;other=¤# N|‎-‎¤# N\n\
en-GE@arab\t\t\t\t\t\t# ¤|؜-# ¤\t\t# ¤|؜-# ¤\n\
en-GE@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
en-HU@arab\t\t\t\t\t\t# ¤|؜-# ¤\t\t# ¤|؜-# ¤\n\
en-HU@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
en-IN@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\n\
en-IT@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t.|,\tone=¤# N|؜-¤# N;other=¤# N|؜-¤# N\n\
en-IT@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t.|,\tone=¤# N|‎-‎¤# N;other=¤# N|‎-‎¤# N\n\
en-LT@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t.|,\tone=¤# N|؜-¤# N;other=¤# N|؜-¤# N\n\
en-LT@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t.|,\tone=¤# N|‎-‎¤# N;other=¤# N|‎-‎¤# N\n\
en-LV@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t.|,\tone=¤# N|؜-¤# N;other=¤# N|؜-¤# N\n\
en-LV@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t.|,\tone=¤# N|‎-‎¤# N;other=¤# N|‎-‎¤# N\n\
en-MV@arab\t\t\t\t\t\t# ¤|؜-# ¤\t\t# ¤|؜-# ¤\n\
en-MV@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
en-NL@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t.|,\tone=¤# N|؜-¤# N;other=¤# N|؜-¤# N\n\
en-NL@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t.|,\tone=¤# N|‎-‎¤# N;other=¤# N|‎-‎¤# N\n\
en-NO@arab\t\t\t\t\t\t# ¤|؜-# ¤\t\t# ¤|؜-# ¤\n\
en-NO@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
en-PL@arab\t\t\t\t\t\t# ¤|؜-# ¤\t\t# ¤|؜-# ¤\n\
en-PL@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
en-PT@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t.|,\tone=¤# N|؜-¤# N;other=¤# N|؜-¤# N\n\
en-PT@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t.|,\tone=¤# N|‎-‎¤# N;other=¤# N|‎-‎¤# N\n\
en-RO@arab\t\t\t\t\t\t# ¤|؜-# ¤\t\t# ¤|؜-# ¤\n\
en-RO@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
en-SE@arab\t\t\t\t\t\t# ¤|؜-# ¤\t\t# ¤|؜-# ¤\n\
en-SE@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
en-SI@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t.|,\tone=¤# N|؜-¤# N;other=¤# N|؜-¤# N\n\
en-SI@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t.|,\tone=¤# N|‎-‎¤# N;other=¤# N|‎-‎¤# N\n\
en-SK@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t.|,\tone=¤# N|؜-¤# N;other=¤# N|؜-¤# N\n\
en-SK@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t.|,\tone=¤# N|‎-‎¤# N;other=¤# N|‎-‎¤# N\n\
en-UA@arab\t\t\t\t\t\t# ¤|؜-# ¤\t\t# ¤|؜-# ¤\n\
en-UA@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
en@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
eo@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
es-419@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-419@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-AR@arabext\t\t\t\t#%|‎-‎#%\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|(¤ #)\t¤ #|(¤ #)\n\
es-BO@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-BO@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-BR@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-BR@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-BZ@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-BZ@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-CL@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-CL@arabext\t\t\t\t#%|‎-‎#%\t¤#|¤‎-‎#\t¤#|¤‎-‎#\t¤#|¤‎-‎#\t¤#|¤‎-‎#\n\
es-CO@arabext\t\t\t\t#%|‎-‎#%\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
es-CR@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-CR@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-CU@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-CU@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-DO@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-DO@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|(¤#)\t¤#|(¤#)\n\
es-EC@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-EC@arabext\t\t\t\t#%|‎-‎#%\t¤#|¤‎-‎#\t¤#|¤‎-‎#\t¤#|¤‎-‎#\t¤#|¤‎-‎#\n\
es-GQ@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-GQ@arabext\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-GT@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-GT@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-HN@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-HN@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-MX@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-MX@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-NI@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-NI@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-PA@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-PA@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-PE@arabext\t\t\t\t#%|‎-‎#%\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
es-PR@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-PR@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-PY@arabext\t\t\t\t#%|‎-‎#%\t¤ #|¤ ‎-‎#\t¤ #|¤ ‎-‎#\t¤ #|¤ ‎-‎#\t¤ #|¤ ‎-‎#\n\
es-SV@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-SV@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-US@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-US@arabext\t\t\t\t#%|‎-‎#%\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
es-UY@arabext\t\t\t\t#%|‎-‎#%\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|(¤ #)\t¤ #|(¤ #)\n\
es-VE@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
es-VE@arabext\t\t\t\t#%|‎-‎#%\t¤#|¤‎-‎#\t¤#|¤‎-‎#\t¤#|¤‎-‎#\t¤#|¤‎-‎#\n\
es@arab\t\t\t\t\t\t\t\t\t\tmany=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
es@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tmany=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
et@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
eu@arab\t\t\t#|-#\t#%؜|-#%؜\t# ¤|-# ¤\t# ¤|-# ¤\t# ¤|-# ¤\t# ¤|-# ¤\t\tone=# N|-# N;other=# N|-# N\n\
eu@arabext\t\t\t\t% #|‎-‎% #\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
ewo@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
fa-AF@arab\t\t\t\t\t\t‎¤ #|؜-‎¤ #\n\
fa-AF@latn\t\t\t\t\t¤ #|‎-¤ #\n\
fa@arab\t٫|٬|-|+|٪|ناعدد|∞\t\t\t#%|؜-#%\t‎¤#|؜-‎¤#\t‎¤#|؜-‎¤#\t‎¤#|؜-‎¤#\t‎¤ #|؜-‎¤ #\t\t\t\t\tE\n\
fa@latn\t.|,|−|+|%|ناعدد|∞\t\t\t\t‎¤ #|‎-‎¤ #\t\t\t\t.|,\t\t\t\tE\n\
ff-Adlm@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
ff-Adlm@latn\t.|⹁|-|+|%|NaN|∞\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t.|⹁\n\
ff@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
fi@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
fil@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
fo@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
fr-CA@arab\t\t\t\t\t\t\t\t\t\tmany=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
fr-CA@arabext\t\t\t\t\t\t\t\t\t\tmany=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
fr-CH@arab\t\t\t\t\t\t\t\t\t.|٬\n\
fr-CH@arabext\t\t\t\t#%|‎-‎#%\t\t\t\t\t.|٬\n\
fr@arab\t٫|٬|-|+|٪|NaN|∞|‏|\t\t\t\t\t\t\t\t\tmany=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
fr@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\t\t\tmany=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
fur@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
fy@arabext\t\t\t\t\t¤ #|¤ #‎-‎\t¤ #|¤ #‎-‎\n\
ga@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tfew=# N|؜-# N;many=# N|؜-# N;one=# N|؜-# N;two=# N|؜-# N;other=# N|؜-# N\n\
ga@arabext\t\t\t\t\t\t\t\t\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;two=# N|‎-‎# N;other=# N|‎-‎# N\n\
gaa@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
gd@arab\t\t\t\t#%|؜-#%\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tfew=# N|؜-# N;one=# N|؜-# N;two=# N|؜-# N;other=# N|؜-# N\n\
gd@arabext\t٫|٬|-|+|٪|NaN|∞|‎|‎\t\t#|-#\t#%|-#%\t¤#|-¤#\t¤#|-¤#\t\t\t\tone=# N|-# N;two=# N|-# N;few=# N|-# N;other=# N|-# N\n\
gl@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
gsw@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
gu@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
guz@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
gv@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tfew=# N|؜-# N;many=# N|؜-# N;one=# N|؜-# N;two=# N|؜-# N;other=# N|؜-# N\n\
gv@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;two=# N|‎-‎# N;other=# N|‎-‎# N\n\
ha@arab\t.|,|-|+|%|NaN|∞\t\t#|-#\t#%|-#%\t# ¤|-# ¤\t# ¤|-# ¤\t# ¤|-# ¤\t# ¤|-# ¤\t.|,\tone=# N|-# N;other=# N|-# N\t\t\t^\n\
ha@arabext\t.|٬|-|+|%|NaN|∞\t\t#|-#\t#%|-#%\t¤ #|-¤ #\t¤ #|-¤ #\t\t\t.|٬\tone=# N|-# N;other=# N|-# N\t\t\t^\n\
haw@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
he@arab\t\t\t\t\t\t\t\t\t\tone=# N|؜-# N;two=# N|؜-# N;other=# N|؜-# N\n\
he@arabext\t\t\t\t\t‏# ‏¤|‏‎-‎# ‏¤\t‏# ‏¤|‏‎-‎# ‏¤\t‏# ‏¤|‏‎-‎# ‏¤\t‏# ‏¤|‏‎-‎# ‏¤\t\tone=# N|‎-‎# N;two=# N|‎-‎# N;other=# N|‎-‎# N\n\
hi@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
hi@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
hr@arab\t\t\t\t\t\t\t\t\t\tfew=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
hr@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tfew=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
hsb@arab\t\t\t\t\t\t\t\t\t\tfew=# N|؜-# N;one=# N|؜-# N;two=# N|؜-# N;other=# N|؜-# N\n\
hsb@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tfew=# N|‎-‎# N;one=# N|‎-‎# N;two=# N|‎-‎# N;other=# N|‎-‎# N\n\
hu@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
hy@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
ia@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
id@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tother=# N|؜-# N\n\
id@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t\tother=# N|‎-‎# N\n\
ie@arabext\t\t\t\t\t¤ #|¤ ‎-‎#\t¤ #|¤ ‎-‎#\t¤ #|¤ ‎-‎#\t¤ #|¤ ‎-‎#\n\
ig@arab\t\t\t#|‏-#\t# %‏|‏-# %‏\t¤#|‏-¤#\t¤#|‏-¤#\t¤#|‏-¤#\t¤#|‏-¤#\t\tother=# N|‏-# N\n\
ig@arabext\t\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
ii@arab\t\t\t\t\t\t\t\t\t\tother=# N|؜-# N\n\
ii@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t\tother=# N|‎-‎# N\n\
is@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
it-CH@arabext\t\t\t\t\t¤ #|¤‎-‎#\t¤ #|¤‎-‎#\t¤ #|¤‎-‎#\t¤ #|¤‎-‎#\n\
it@arab\t\t\t\t\t\t\t\t\t\tmany=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
it@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tmany=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
ja@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tother=#N|؜-#N\n\
ja@arabext\t\t\t\t\t\t\t\t\t\tother=#N|‎-‎#N\n\
jgo@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
jmc@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
jmc@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
jv@arab\t\t\t\t\t\t\t\t\t\tother=# N|؜-# N\n\
jv@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t\tother=# N|‎-‎# N\n\
ka@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
kab@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
kab@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
kam@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
kde@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tother=# N|؜-# N\n\
kde@arabext\t\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
kea-CV@arab\t\t\t\t\t\t\t\t\t$| \tother=# N|؜-# N\n\
kea-CV@arabext\t\t\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t$| \tother=# N|‎-‎# N\n\
kea@arab\t\t\t\t\t\t\t\t\t\tother=# N|؜-# N\n\
kea@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\t\t\tother=# N|‎-‎# N\n\
kgp@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
khq@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
khq@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
ki@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
kk-Arab@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
kk-CN@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
kk@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
kkj@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
kl@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
kl@arabext\t\t\t\t# %|‎-‎# %\t¤#|¤‎-‎#\t¤#|¤‎-‎#\t¤#|¤‎-‎#\t¤#|¤‎-‎#\n\
kln@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
km@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tother=# N|؜-# N\n\
km@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t\t\t\tother=# N|‎-‎# N\n\
km@khmr\t,|.|-|+|%|NaN|∞\t\t\t\t\t\t\t\t,|.\n\
kn@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
ko@arab\t\t\t#|‏-#\t#%؜|‏-#%؜\t# ¤|‏-# ¤\t#¤|‏-#¤\t# ¤|‏-# ¤\t#¤|‏-#¤\t\tother=# N|‏-# N\n\
ko@arabext\t\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
kok-Latn@deva\t.|,|-|+|%|NaN|∞\n\
kok@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
kok@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
kok@deva\t.|,|-|+|%|0/0|∞\n\
ks-Deva@arab\t\t\t\t\t\t# ¤|؜-# ¤\t\t# ¤|؜-# ¤\n\
ks-Deva@arabext\t\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
ks@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
ks@latn\t.|،|-|+|%|NaN|∞\t\t#|-#\t#%|-#%\t¤#|-¤#\t¤#|-¤#\t¤#|-¤#\t¤#|-¤#\t.|،\tone=# N|-# N;other=# N|-# N\t\t\tE\n\
ksb@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
ksb@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
ksf@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
ksh@arab\t\t\t\t\t\t\t\t\t\tone=# N|؜-# N;zero=# N|؜-# N;other=# N|؜-# N\n\
ksh@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tone=# N|‎-‎# N;zero=# N|‎-‎# N;other=# N|‎-‎# N\n\
ku-IQ@arabext\t\t\t\t#%|‎-‎#%\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
ku@arabext\t\t\t\t%#|‎-‎%#\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
kw@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tfew=# N|؜-# N;many=# N|؜-# N;one=# N|؜-# N;two=# N|؜-# N;zero=# N|؜-# N;other=# N|؜-# N\n\
kw@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;two=# N|‎-‎# N;zero=# N|‎-‎# N;other=# N|‎-‎# N\n\
kxv-Deva@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
kxv-Orya@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
kxv-Telu@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
kxv@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
ky@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
lb@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
lg@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
lg@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
lij@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
lmo@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
ln@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
lo@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tother=# N|؜-# N\n\
lo@arabext\t\t\t\t\t¤#|¤‎-‎#\t¤#|¤‎-‎#\t¤#|¤‎-‎#\t¤#|¤‎-‎#\t\tother=# N|‎-‎# N\n\
lo@laoo\t\t\t\t\t\t\t\t\t\t\t3,3,other=#[ພັນ];=1=#[ພັນ]|4,3,other=#[ພັນ]|5,3,other=#[ພັນ]|6,6,other=#[ລ້ານ];=1=#[ລ້ານ]|7,6,other=#[ລ້ານ]|8,6,other=#[ລ້ານ]|9,9,other=#[ຕື້];=1=#[ຕື້]|10,9,other=#[ຕື້]|11,9,other=#[ຕື້]|12,9,other=#[ຕື້]|13,12,other=#[ພັນຕື້]\t3,3,other=#[ພັນ];=1=#[ພັນ]|4,3,other=#[ພັນ]|5,3,other=#[ພັນ]|6,6,other=#[ລ້ານ];=1=#[ລ້ານ]|7,6,other=#[ລ້ານ]|8,6,other=#[ລ້ານ]|9,9,other=#[ພັນລ້ານ];=1=#[ພັນລ້ານ]|10,9,other=#[ພັນລ້ານ]|11,9,other=#[ພັນລ້ານ]|12,9,other=#[ພັນລ້ານ]|13,12,other=#[ລ້ານລ້ານ]\t\t3,3,*:¤#[ພັນ]|4,3,*:¤#[ພັນ]|5,3,*:¤#[ພັນ]|6,6,*:¤#[ລ້ານ]|7,6,*:¤#[ລ້ານ]|8,6,*:¤#[ລ້ານ]|9,9,*:¤#[ຕື້]|10,9,*:¤#[ຕື້]|11,9,*:¤#[ຕື້]|12,9,*:¤#[ຕື້]|13,12,*:¤#[ພັນຕື້]\n\
lrc@latn\t.|,|-|+|%|NaN|∞\t\t#|-#\t#%|-#%\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t.|,\tone=# N|-# N;other=# N|-# N\t\t\tE\n\
lt@arab\t\t\t\t\t\t\t\t\t\tfew=# N|؜-# N;many=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
lt@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
lu@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
lu@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
luo@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
luo@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
luy@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
luy@arabext\t\t\t\t\t¤#|¤‎-‎ #\t¤#|¤‎-‎ #\t¤#|¤‎-‎ #\t¤#|¤‎-‎ #\n\
lv@arab\t\t\t\t\t\t\t\t\t\tone=# N|؜-# N;zero=# N|؜-# N;other=# N|؜-# N\n\
lv@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tone=# N|‎-‎# N;zero=# N|‎-‎# N;other=# N|‎-‎# N\n\
mai@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
mas@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
mer@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
mfe@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
mg@arab\t\t\t\t\t\t\t\t#¤|؜-#¤\n\
mg@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
mgh@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
mi@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
mk@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
ml@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
mn@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
mn@mong\t,| |-|+|%|NaN|∞\t\t\t\t\t\t\t\t,| \n\
mni@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
mr@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
ms-BN@arab\t\t\t\t\t\t# ¤|؜-# ¤\n\
ms-BN@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
ms-ID@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
ms@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tother=# N|؜-# N\n\
ms@arabext\t.|٬|-|+|٪|NaN|∞\t\t\t\t\t\t\t\t.|٬\tother=# N|‎-‎# N\n\
mt@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tfew=# N|؜-# N;many=# N|؜-# N;one=# N|؜-# N;two=# N|؜-# N;other=# N|؜-# N\n\
mt@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;two=# N|‎-‎# N;other=# N|‎-‎# N\n\
mua@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
my@arab\t\t\t\t\t\t\t\t\t\tother=# N|؜-# N\n\
my@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t\tother=# N|‎-‎# N\n\
mzn@latn\t.|,|-|+|%|NaN|∞\t\t#|-#\t#%|-#%\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t.|,\tone=# N|-# N;other=# N|-# N\t\t\tE\n\
naq@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tone=# N|؜-# N;two=# N|؜-# N;other=# N|؜-# N\n\
naq@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t\tone=# N|‎-‎# N;two=# N|‎-‎# N;other=# N|‎-‎# N\n\
nb@arab\t٫| |−|+|٪|NaN|∞\t\t\t# %؜|؜-# %؜\t¤ #|؜-¤ #\t¤ #|؜-¤ #\t¤ #|؜-¤ #\t¤ #|؜-¤ #\t٫| \n\
nb@arabext\t,| |−|+|٪|NaN|∞\t\t\t# %|‎-‎# %\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t,| \n\
nb@bali\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@beng\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@brah\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@cakm\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@cham\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@deva\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@fullwide\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@gujr\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@guru\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@hanidec\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@java\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@kali\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@khmr\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@knda\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@lana\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@lanatham\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@laoo\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@lepc\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@limb\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@mlym\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@mong\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@mtei\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@mymr\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@mymrshan\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@nkoo\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@olck\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@orya\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@osma\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@saur\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@shrd\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@sora\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@sund\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@takr\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@talu\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@tamldec\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@telu\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@thai\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@tibt\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nb@vaii\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nd@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
nds@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
ne@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\n\
ne@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
ne@latn\t\t3,2|3,3|3,2|3,2|3,2|3,2|1\n\
nl@arab\t\t\t\t# %؜|؜-# %؜\n\
nl@arabext\t\t\t\t\t¤ #|¤ ‎-‎#\t¤ #|¤ ‎-‎#\n\
nmg@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
nn@arab\t٫| |−|+|٪|NaN|∞\t\t\t# %؜|؜-# %؜\t¤ #|؜-¤ #\t¤ #|؜-¤ #\t¤ #|؜-¤ #\t¤ #|؜-¤ #\t٫| \n\
nn@arabext\t,| |−|+|٪|NaN|∞\t\t\t# %|‎-‎# %\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t,| \n\
nn@bali\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@beng\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@brah\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@cakm\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@cham\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@deva\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@fullwide\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@gujr\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@guru\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@hanidec\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@java\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@kali\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@khmr\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@knda\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@lana\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@lanatham\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@laoo\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@lepc\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@limb\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@mlym\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@mong\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@mtei\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@mymr\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@mymrshan\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@nkoo\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@olck\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@orya\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@osma\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@saur\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@shrd\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@sora\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@sund\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@takr\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@talu\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@tamldec\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@telu\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@thai\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@tibt\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nn@vaii\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nnh@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
no@arab\t٫| |−|+|٪|NaN|∞\t\t\t# %؜|؜-# %؜\t¤ #|؜-¤ #\t¤ #|؜-¤ #\t¤ #|؜-¤ #\t¤ #|؜-¤ #\t٫| \n\
no@arabext\t,| |−|+|٪|NaN|∞\t\t\t# %|‎-‎# %\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t,| \n\
no@bali\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@beng\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@brah\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@cakm\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@cham\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@deva\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@fullwide\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@gujr\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@guru\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@hanidec\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@java\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@kali\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@khmr\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@knda\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@lana\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@lanatham\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@laoo\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@lepc\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@limb\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@mlym\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@mong\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@mtei\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@mymr\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@mymrshan\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@nkoo\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@olck\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@orya\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@osma\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@saur\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@shrd\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@sora\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@sund\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@takr\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@talu\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@tamldec\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@telu\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@thai\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@tibt\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
no@vaii\t\t\t\t\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\t¤ #|-¤ #\n\
nqo@arab\t\t\t\t\t\t\t\t\t\tother=# N|؜-# N\n\
nqo@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t\tother=# N|‎-‎# N\n\
nso@arab\t\t\t\t\t\t\t\t#¤|؜-#¤\n\
nso@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
nus@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
nyn@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
nyn@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
oc-ES@adlm\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@bali\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@beng\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@brah\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@cakm\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@cham\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@deva\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@fullwide\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@gong\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@gonm\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@gujr\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@guru\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@hanidec\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@hmnp\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@java\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@kali\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@khmr\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@knda\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@lana\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@lanatham\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@laoo\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@lepc\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@limb\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@mlym\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@mong\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@mtei\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@mymr\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@mymrshan\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@nkoo\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@olck\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@orya\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@osma\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@rohg\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@saur\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@shrd\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@sora\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@sund\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@takr\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@talu\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@tamldec\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@telu\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@thai\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@tibt\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc-ES@vaii\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
oc@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
oc@arabext\t\t\t\t# %|‎-‎# %\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
om@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
om@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
or@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
os@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
pa-Arab@arab\t٫|٬|-|+|٪|NaN|∞\t3,3|3,3|3,3|3,3|3,3|3,3|1\t#|؜-#\t#%؜|؜-#%؜\t# ¤|؜-# ¤\t# ¤|؜-# ¤\t# ¤|؜-# ¤\t# ¤|؜-# ¤\t٫|٬\tone=# N|؜-# N;other=# N|؜-# N\t\t\tاس\n\
pa-Arab@latn\t\t3,3|3,3|3,3|3,3|3,3|3,3|1\t#|‎-#\t#%|‎-#%\t¤ #|‎-¤ #\t¤ #|‎-¤ #\t¤ #|‎-¤ #\t¤ #|‎-¤ #\t\tone=# N|‎-# N;other=# N|‎-# N\n\
pa-PK@arab\t٫|٬|-|+|٪|NaN|∞\t3,3|3,3|3,3|3,3|3,3|3,3|1\t#|؜-#\t#%؜|؜-#%؜\t# ¤|؜-# ¤\t# ¤|؜-# ¤\t# ¤|؜-# ¤\t# ¤|؜-# ¤\t٫|٬\tone=# N|؜-# N;other=# N|؜-# N\t\t\tاس\n\
pa-PK@latn\t\t3,3|3,3|3,3|3,3|3,3|3,3|1\t#|‎-#\t#%|‎-#%\t¤ #|‎-¤ #\t¤ #|‎-¤ #\t¤ #|‎-¤ #\t¤ #|‎-¤ #\t\tone=# N|‎-# N;other=# N|‎-# N\n\
pa@arab\t.|,|-|+|%|NaN|∞\t3,2|3,3|3,2|3,2|3,2|3,2|1\t#|-#\t#%|-#%\t¤#|-¤#\t¤#|-¤#\t¤#|-¤#\t¤ #|-¤ #\t.|,\tone=# N|-# N;other=# N|-# N\t\t\tE\n\
pa@arabext\t٫|,|-|+|٪|NaN|∞\t\t#|-#\t#%|-#%\t¤#|-¤#\t¤#|-¤#\t\t\t٫|,\tone=# N|-# N;other=# N|-# N\n\
pcm@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
pcm@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
pl@arab\t\t\t\t\t\t\t\t\t\tfew=# N|؜-# N;many=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
pl@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\t\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
pms@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
prg@arab\t\t\t\t\t\t\t\t\t\tone=# N|؜-# N;zero=# N|؜-# N;other=# N|؜-# N\n\
prg@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tone=# N|‎-‎# N;zero=# N|‎-‎# N;other=# N|‎-‎# N\n\
ps@arab\t\t\t\t\t\t\t\t#¤|؜-#¤\t\t\t\t\t^\n\
ps@latn\t,|.|−|+|%|NaN|∞\t\t#|‎-#\t#%|‎-#%\t¤ #|‎-¤ #\t¤ #|‎-¤ #\t\t\t,|.\tone=# N|‎-# N;other=# N|‎-# N\t\t\tE\n\
pt-AO@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
pt-CH@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
pt-CV@arab\t\t\t\t\t\t\t\t\t$| \tmany=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
pt-CV@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t$| \tmany=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
pt-GQ@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
pt-GW@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
pt-LU@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
pt-MO@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
pt-MZ@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
pt-PT@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
pt-ST@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
pt-TL@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|(# ¤)\t# ¤|(# ¤)\n\
pt@arab\t\t\t\t\t\t\t\t\t\tmany=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
pt@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t\tmany=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
qu@arabext\t\t\t\t# %|‎-‎# %\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
raj@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
rm@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
rn@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
rn@arabext\t\t\t\t# %|‎-‎# %\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
ro@arab\t\t\t\t\t\t\t\t\t\tfew=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
ro@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\t\t\tfew=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
rof@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
rof@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
ru@arab\t\t\t\t\t\t\t\t\t\tfew=# N|؜-# N;many=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
ru@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
rw@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
rwk@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
rwk@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
sa@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t#¤|؜-#¤\n\
sa@arabext\t\t\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
sah@arab\t\t\t\t\t\t\t\t\t\tother=# N|؜-# N\n\
sah@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tother=# N|‎-‎# N\n\
saq@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
sat@arab\t\t\t\t\t\t\t\t\t\tone=# N|؜-# N;two=# N|؜-# N;other=# N|؜-# N\n\
sat@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t\tone=# N|‎-‎# N;two=# N|‎-‎# N;other=# N|‎-‎# N\n\
sbp@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
sbp@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
sc@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
scn@arab\t\t\t\t\t\t\t\t\t\tmany=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
scn@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t\tmany=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
sd-Deva@arab\t٫|٬|-|+|٪|NaN|∞\t\t\t\t\t\t\t\t٫|٬\n\
sd-Deva@arabext\t.|٬|-|+|٪|NaN|∞\t3,3|0,0|3,3|3,3|3,3|3,3|1\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t.|٬\n\
sd-Deva@deva\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
sd-IN@arab\t٫|٬|-|+|٪|NaN|∞\t\t\t\t\t\t\t\t٫|٬\n\
sd-IN@arabext\t.|٬|-|+|٪|NaN|∞\t3,3|0,0|3,3|3,3|3,3|3,3|1\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t.|٬\n\
sd-IN@deva\t.|,|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|,\n\
sd@arabext\t.|،|-|+|٪|NaN|∞\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t\t\t.|،\n\
sd@deva\t.|،|-|+|%|NaN|∞\t\t\t\t\t\t\t\t.|،\n\
sd@latn\t.|,|-|+|%|NaN|∞\t\t#|-#\t#%|-#%\t¤ #|-¤ #\t¤ #|-¤ #\t¤#|(¤#)\t¤ #|(¤ #)\t.|,\tone=# N|-# N;other=# N|-# N\t\t\tE\n\
se@arab\t\t\t\t\t\t\t\t\t\tone=# N|؜-# N;two=# N|؜-# N;other=# N|؜-# N\n\
se@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tone=# N|‎-‎# N;two=# N|‎-‎# N;other=# N|‎-‎# N\n\
seh@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
seh@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
ses@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tother=# N|؜-# N\n\
ses@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t\tother=# N|‎-‎# N\n\
sg@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tother=# N|؜-# N\n\
sg@arabext\t\t\t\t\t¤#|¤‎-‎#\t¤#|¤‎-‎#\t¤#|¤‎-‎#\t¤#|¤‎-‎#\t\tother=# N|‎-‎# N\n\
shi@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tfew=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
shi@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t\tfew=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
shn@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
si@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tone=N#|N؜-#;other=N#|N؜-#\n\
si@arabext\t\t\t\t\t\t\t\t\t\tone=N#|N‎-‎#;other=N#|N‎-‎#\n\
sk@arab\t\t\t\t\t\t\t\t\t\tfew=# N|؜-# N;many=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
sk@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\t\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
sl@arab\t\t\t\t\t\t\t\t\t\tfew=# N|؜-# N;one=# N|؜-# N;two=# N|؜-# N;other=# N|؜-# N\n\
sl@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\t\t\tfew=# N|‎-‎# N;one=# N|‎-‎# N;two=# N|‎-‎# N;other=# N|‎-‎# N\n\
smn@arab\t\t\t\t\t\t\t\t\t\tone=# N|؜-# N;two=# N|؜-# N;other=# N|؜-# N\n\
smn@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tone=# N|‎-‎# N;two=# N|‎-‎# N;other=# N|‎-‎# N\n\
sn@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
so@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\t\t\t\tE\n\
so@arabext\t\t\t\t\t\t\t\t\t\t\t\t\tE\n\
so@bali\t.|,|-|+|%|NaN|∞\n\
so@cham\t.|,|-|+|%|NaN|∞\n\
so@gong\t.|,|-|+|%|NaN|∞\n\
so@kali\t.|,|-|+|%|NaN|∞\n\
so@knda\t.|,|-|+|%|NaN|∞\n\
so@lana\t.|,|-|+|%|NaN|∞\n\
so@lanatham\t.|,|-|+|%|NaN|∞\n\
so@lepc\t.|,|-|+|%|NaN|∞\n\
so@limb\t.|,|-|+|%|NaN|∞\n\
so@mong\t.|,|-|+|%|NaN|∞\n\
so@mymr\t.|,|-|+|%|NaN|∞\n\
so@mymrshan\t.|,|-|+|%|NaN|∞\n\
so@sund\t.|,|-|+|%|NaN|∞\n\
so@takr\t.|,|-|+|%|NaN|∞\n\
so@talu\t.|,|-|+|%|NaN|∞\n\
so@tamldec\t.|,|-|+|%|NaN|∞\n\
so@telu\t.|,|-|+|%|NaN|∞\n\
so@thai\t.|,|-|+|%|NaN|∞\n\
so@tibt\t.|,|-|+|%|NaN|∞\n\
so@vaii\t.|,|-|+|%|NaN|∞\n\
sq@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
sr@arab\t\t\t\t\t\t\t\t\t\tfew=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
sr@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\t\t\tfew=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
st@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
st@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
su@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tother=# N|؜-# N\n\
su@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t\tother=# N|‎-‎# N\n\
sv@arab\t٫| |−|+|٪|NaN|∞\t\t\t\t\t\t\t\t٫| \t\t\t\t×۱۰^\n\
sv@arabext\t,| |−|+|٪|NaN|∞\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t,| \n\
sw@arab\t\t\t\t\t\t\t\t\t\tone=# N|؜-# N;other=N #|N ؜-#\n\
sw@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t\tone=# N|‎-‎# N;other=N #|N ‎-‎#\n\
syr@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
szl@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
ta-MY@arab\t\t3,3|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t# ¤|؜-# ¤\n\
ta-MY@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
ta-MY@tamldec\t\t\t\t\t¤#|-¤#\n\
ta-SG@arab\t\t3,3|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t# ¤|؜-# ¤\n\
ta-SG@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
ta-SG@tamldec\t\t\t\t\t¤#|-¤#\n\
ta@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
te@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
teo@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
tg@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
th@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tother=# N|؜-# N\n\
th@arabext\t\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
ti@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
ti@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
tk@arabext\t٫|٬|-|+|٪|San däl|∞\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
tn@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
tn@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
to@arab\t\t\t#|‏-#\t#%؜|‏-#%؜\t# ¤|‏-# ¤\t# ¤|‏-# ¤\t# ¤|‏-# ¤\t# ¤|‏-# ¤\t\tother=N #|N ‏-#\n\
to@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t\tother=N #|N ‎-‎#\n\
tok@arab\t\t2,2|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
tok@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
tr-TR@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t,|.\tone=¤# N|؜-¤# N;other=¤# N|؜-¤# N\n\
tr-TR@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\t,|.\tone=¤# N|‎-‎¤# N;other=¤# N|‎-‎¤# N\n\
tr@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
tr@arabext\t\t\t\t%#|‎-‎%#\n\
tt@arabext\t\t\t\t# %|‎-‎# %\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
twq@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
twq@arabext\t\t\t\t\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
tyv@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
tzm@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
ug@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
uk@arab\t\t\t\t\t\t\t\t\t\tfew=# N|؜-# N;many=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
uk@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tfew=# N|‎-‎# N;many=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
ur@arab\t،|,|-|+|٪|NaN|∞||\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t،|,\t\t\t\tE\n\
ur@arabext\t٫|٬|-|+|%|NaN|∞\n\
uz-AF@arab\t\t\t\t\t\t\t\t# ¤|؜-# ¤\t\t\t\t\tاس\n\
uz-AF@latn\t,|.|−|+|%|NaN|∞\t\t#|‎-#\t#%|‎-#%\t¤ #|‎-¤ #\t¤ #|‎-¤ #\t¤ #|‎-¤ #\t¤ #|‎-¤ #\t,|.\tone=# N|‎-# N;other=# N|‎-# N\n\
uz-Arab@arab\t\t\t\t\t\t\t\t# ¤|؜-# ¤\t\t\t\t\tاس\n\
uz-Arab@latn\t,|.|−|+|%|NaN|∞\t\t#|‎-#\t#%|‎-#%\t¤ #|‎-¤ #\t¤ #|‎-¤ #\t¤ #|‎-¤ #\t¤ #|‎-¤ #\t,|.\tone=# N|‎-# N;other=# N|‎-# N\n\
uz-Cyrl@arab\t٫|٬|-|+|٪|ҳақиқий сон эмас|∞\t\t#|-#\t#%؜|-#%؜\t# ¤|-# ¤\t# ¤|-# ¤\t# ¤|-# ¤\t# ¤|-# ¤\t\tone=# N|-# N;other=# N|-# N\t\t\tاس\n\
uz-Cyrl@arabext\t٫|٬|-|+|٪|ҳақиқий сон эмас|∞\n\
uz@arab\t\t\t\t\t\t\t\t#¤|؜-#¤\t\t\t\t\t^\n\
uz@arabext\t٫|٬|-|+|٪|son emas|∞\t\t#|-#\t#%|-#%\t# ¤|-# ¤\t# ¤|-# ¤\t\t\t\tone=# N|-# N;other=# N|-# N\n\
vai@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
vec@arab\t\t\t\t\t\t\t\t\t\tmany=# N|؜-# N;one=# N|؜-# N;other=# N|؜-# N\n\
vec@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tmany=# N|‎-‎# N;one=# N|‎-‎# N;other=# N|‎-‎# N\n\
vi@arab\t\t\t\t\t\t\t\t\t\tother=# N|؜-# N\n\
vi@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t\tother=# N|‎-‎# N\n\
vmw@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
vun@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
vun@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
wae@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
wo@arab\t\t\t\t\t\t\t\t\t\tother=# N|؜-# N\n\
wo@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t\tother=# N|‎-‎# N\n\
xh@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
xh@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
xnr@arab\t\t3,2|3,3|3,3|3,3|3,3|3,3|1\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
xnr@arabext\t\t\t\t\t\t\t¤#|‎-‎¤#\t¤#|‎-‎¤#\n\
xog@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
yav@arabext\t\t\t\t\t# ¤|‎-‎# ¤\t# ¤|‎-‎# ¤\n\
yi@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
yo@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tother=# N|؜-# N\n\
yo@arabext\t\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
yrl@arabext\t\t\t\t\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\t¤ #|‎-‎¤ #\n\
yue@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\t\tother=# N|؜-# N\n\
yue@arabext\t\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
zgh@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
zgh@arabext\t\t\t\t# %|‎-‎# %\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\t#¤|‎-‎#¤\n\
zh-HK@arab\t٫|٬|-|+|٪|非數值|∞|؜|\t\t#|-#\t#%؜|-#%؜\t# ¤|-# ¤\t#¤|-#¤\t# ¤|-# ¤\t#¤|-#¤\t\tother=# N|-# N\n\
zh-HK@arabext\t٫|٬|-|+|٪|非數值|∞||‎\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
zh-Hans-HK@arab\t\t\t\t\t\t\t\t\t\tother=# N|؜-# N\n\
zh-Hans-HK@arabext\t\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
zh-Hans-MO@arab\t\t\t\t\t\t\t\t\t\tother=# N|؜-# N\n\
zh-Hans-MO@arabext\t\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
zh-Hans-SG@arab\t\t\t\t\t\t\t\t\t\tother=# N|؜-# N\n\
zh-Hans-SG@arabext\t\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
zh-Hant@arab\t٫|٬|-|+|٪|非數值|∞|؜|\t\t#|-#\t#%؜|-#%؜\t# ¤|-# ¤\t#¤|-#¤\t# ¤|-# ¤\t#¤|-#¤\t\tother=# N|-# N\n\
zh-Hant@arabext\t٫|٬|-|+|٪|非數值|∞||‎\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
zh-MO@arab\t٫|٬|-|+|٪|非數值|∞|؜|\t\t#|-#\t#%؜|-#%؜\t# ¤|-# ¤\t#¤|-#¤\t# ¤|-# ¤\t#¤|-#¤\t\tother=# N|-# N\n\
zh-MO@arabext\t٫|٬|-|+|٪|非數值|∞||‎\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
zh-SG@arab\t\t\t\t\t\t\t\t\t\tother=# N|؜-# N\n\
zh-SG@arabext\t\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
zh-TW@arab\t٫|٬|-|+|٪|非數值|∞|؜|\t\t#|-#\t#%؜|-#%؜\t# ¤|-# ¤\t#¤|-#¤\t# ¤|-# ¤\t#¤|-#¤\t\tother=# N|-# N\n\
zh-TW@arabext\t٫|٬|-|+|٪|非數值|∞||‎\t\t\t\t\t\t\t\t\tother=# N|‎-‎# N\n\
zh@arab\t\t\t\t\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t¤#|؜-¤#\t\tother=#N|؜-#N\n\
zh@arabext\t\t\t\t\t\t\t\t\t\tother=#N|‎-‎#N\n\
zu@arab\t\t\t\t\t\t#¤|؜-#¤\t\t#¤|؜-#¤\n\
";
