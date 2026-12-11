//! "Account based in" countries: the flag table, region kinds and the blocked
//! list. Port of the extension's `Countries.java`, which follows Control Panel
//! for Twitter (MIT, © 2019 Jonny Buchanan); the country name table is
//! X-Posed's (MIT, Alexander Hagenah).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

/// `XX:country name|alias;` pairs; a two-letter code is a regional-indicator
/// flag, a longer code (England, Scotland, Wales) is spelled out.
const FLAG_DATA: &str = "AD:andorra;AE:uae|united arab emirates;AF:afghanistan;AG:antigua and barbuda;AI:anguilla;AL:albania;AM:armenia;AO:angola;AQ:antarctica;AR:argentina;AS:american samoa;AT:austria;AU:australia;AW:aruba;AX:aland islands;AZ:azerbaijan;BA:bosnia|bosnia and herzegovina;BB:barbados;BD:bangladesh;BE:belgium;BF:burkina faso;BG:bulgaria;BH:bahrain;BI:burundi;BJ:benin;BL:saint barthelemy;BM:bermuda;\
BN:brunei|brunei darussalam;BO:bolivia|bolivia (plurinational state of);BQ:bonaire|bonaire, sint eustatius and saba;BR:brazil;BS:bahamas;BT:bhutan;BV:bouvet island;BW:botswana;BY:belarus;BZ:belize;CA:canada;CC:cocos (keeling) islands;CD:congo-kinshasa|democratic republic of the congo|dr congo;CF:central african republic;CG:congo|congo-brazzaville|republic of the congo;CH:switzerland;\
CI:ivoire|ivory coast|cote d'ivoire|cote divoire;CK:cook islands;CL:chile;CM:cameroon;CN:china;CO:colombia;CR:costa rica;CU:cuba;CV:cabo verde|cape verde;CW:curacao|curaçao;CX:christmas island;CY:cyprus;CZ:czech republic|czechia;DE:germany;DJ:djibouti;DK:denmark;DM:dominica;DO:dominican republic;DZ:algeria;EC:ecuador;EE:estonia;EG:egypt;EH:western sahara;ER:eritrea;ES:spain;ET:ethiopia;EU:europe|european union;FI:finland;\
FJ:fiji;FK:falkland islands|falkland islands (malvinas);FM:federated states of micronesia|micronesia|micronesia (federated states of);FO:faroe islands;FR:france;GA:gabon;GB:britain|great britain|uk|united kingdom|united kingdom of great britain and northern ireland;GD:grenada;GE:georgia;GF:french guiana;GG:guernsey;GH:ghana;GI:gibraltar;GL:greenland;GM:gambia;GN:guinea;GP:guadeloupe;\
GQ:equatorial guinea;GR:greece;GS:south georgia and the south sandwich islands;GT:guatemala;GU:guam;GW:guinea-bissau;GY:guyana;HK:china, hong kong special administrative region|hong kong;HM:heard island and mcdonald islands;HN:honduras;HR:croatia;HT:haiti;HU:hungary;ID:indonesia;IE:ireland;IL:israel;IM:isle of man;IN:india;IO:british indian ocean territory;IQ:iraq;\
IR:iran|iran (islamic republic of);IS:iceland;IT:italy;JE:jersey;JM:jamaica;JO:jordan;JP:japan;KE:kenya;KG:kyrgyzstan;KH:cambodia;KI:kiribati;KM:comoros;KN:saint kitts and nevis;KP:north korea|s republic of korea;KR:korea|republic of korea|south korea;KW:kuwait;KY:cayman islands;KZ:kazakhstan;LA:laos|s democratic republic;LB:lebanon;LC:saint lucia;LI:liechtenstein;LK:sri lanka;LR:liberia;\
LS:lesotho;LT:lithuania;LU:luxembourg;LV:latvia;LY:libya;MA:morocco;MC:monaco;MD:moldova|republic of moldova;ME:montenegro;MF:saint martin|saint martin (french part);MG:madagascar;MH:marshall islands;MK:macedonia|north macedonia;ML:mali;MM:burma|myanmar;MN:mongolia;MO:china, macao special administrative region|macao|macau;MP:northern mariana islands;MQ:martinique;MR:mauritania;MS:montserrat;\
MT:malta;MU:mauritius;MV:maldives;MW:malawi;MX:mexico;MY:malaysia;MZ:mozambique;NA:namibia;NC:new caledonia;NE:niger;NF:norfolk island;NG:nigeria;NI:nicaragua;NL:netherlands|netherlands (kingdom of the);NO:norway;NP:nepal;NR:naoero|nauru;NU:niue;NZ:new zealand;OM:oman;PA:panama;PE:peru;PF:french polynesia;PG:papua new guinea;PH:philippines;PK:pakistan;PL:poland;PM:saint pierre and miquelon;\
PN:pitcairn;PR:puerto rico;PS:palestine|state of palestine;PT:portugal;PW:palau;PY:paraguay;QA:qatar;RE:reunion|réunion;RO:romania;RS:serbia;RU:russia|russian federation;RW:rwanda;SA:saudi arabia;SB:solomon islands;SC:seychelles;SD:sudan;SE:sweden;SG:singapore;SH:saint helena;SI:slovenia;SJ:svalbard|svalbard and jan mayen|svalbard and jan mayen islands;SK:slovakia;SL:sierra leone;SM:san marino;\
SN:senegal;SO:somalia;SR:suriname;SS:south sudan;ST:sao tome and principe;SV:el salvador;SX:sint maarten|sint maarten (dutch part);SY:syria|syrian arab republic;SZ:eswatini|swaziland;TC:turks and caicos islands;TD:chad;TF:french southern territories;TG:togo;TH:thailand;TJ:tajikistan;TK:tokelau;TL:east timor|timor-leste;TM:turkmenistan;TN:tunisia;TO:tonga;TR:turkey|türkiye;TT:trinidad and tobago;\
TV:tuvalu;TW:taiwan;TZ:tanzania|united republic of tanzania;UA:ukraine;UG:uganda;UM:united states minor outlying islands;US:united states|united states of america|us|usa;UY:uruguay;UZ:uzbekistan;VA:holy see|vatican city;VC:saint vincent and the grenadines;VE:venezuela|venezuela (bolivarian republic of);VG:british virgin islands;VI:u.s. virgin islands|united states virgin islands|us virgin islands;\
VN:viet nam|vietnam;VU:vanuatu;WF:wallis and futuna|wallis and futuna islands;WS:samoa;XK:kosovo;YE:yemen;YT:mayotte;ZA:south africa;ZM:zambia;ZW:zimbabwe;\u{1f3f4}\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}:england;\u{1f3f4}\u{e0067}\u{e0062}\u{e0073}\u{e0063}\u{e0074}\u{e007f}:scotland;\u{1f3f4}\u{e0067}\u{e0062}\u{e0077}\u{e006c}\u{e0073}\u{e007f}:wales";

pub const EU: &str = "europe";
pub const LATIN_AMERICA: &str = "latin america";
pub const NORTH_AMERICA: &str = "north america";
pub const SOUTHEAST_ASIA: &str = "southeast asia";
pub const SOUTH_ASIA: &str = "south asia";
pub const CENTRAL_ASIA: &str = "central asia";
pub const NORTH_ASIA: &str = "north asia";
pub const WEST_ASIA: &str = "west asia";
pub const EAST_ASIA: &str = "east asia";
pub const AFRICA: &str = "africa";
pub const EUROPE_NON_EU: &str = "europe non-eu";
pub const ASIA: &str = "asia";
pub const AMERICAS: &str = "americas";
pub const OCEANIA: &str = "oceania";
pub const OTHER_REGION: &str = "region";

fn region_word() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"\b(?:asia|europe|eu|africa|america|americas|caribbean|australasia|oceania|pacific|middle east)\b").unwrap()
    })
}
fn west_asia_pat() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r".*\b(?:west|western|southwest|south-west) asia.*").unwrap())
}
fn non_eu_pat() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r".*\bnon[- ]?eu\b.*").unwrap())
}
fn eu_pat() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?:the )?eu\b.*").unwrap())
}
fn southeast_asia_pat() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r".*\b(?:southeast|south-east|south east) asia.*").unwrap())
}
fn south_asia_pat() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r".*\b(?:south|southern) asia.*").unwrap())
}
fn central_asia_pat() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r".*\b(?:central|middle) asia.*").unwrap())
}
fn north_asia_pat() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r".*\b(?:north|northern) asia.*").unwrap())
}
fn east_asia_pat() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r".*\b(?:east|eastern) asia.*").unwrap())
}

/// The ad-label test, shared with the engine: a line that is nothing but an ad
/// word ("Ad", "#ad", "(إعلان)") decorated with non-letters on either side.
pub fn ad_label_regex() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?iu)^[^\p{L}\p{N}_]*(?:ad|promoted|إعلان)[^\p{L}\p{N}_]*$").unwrap()
    })
}

fn regional_indicator(code: &str) -> String {
    let mut sb = String::new();
    for c in code.chars() {
        sb.push(char::from_u32(0x1F1E6 + c as u32 - 'A' as u32).unwrap());
    }
    sb
}

/// Lookup key: accents removed, curly apostrophes straightened, trimmed,
/// lowercased, spaces collapsed. Mirrors `Countries.key` (Java NFKD + `\p{M}`).
pub fn key(name: &str) -> String {
    let mut s = String::new();
    for ch in name.nfkd() {
        if !is_mark(ch) {
            s.push(ch);
        }
    }
    let s = s
        .replace('\u{2018}', "'")
        .replace('\u{2019}', "'")
        .replace('\u{02bc}', "'");
    let lowered = s.trim().to_lowercase();
    // Collapse runs of whitespace (Java replaces \s+ with one space).
    let mut out = String::with_capacity(lowered.len());
    let mut in_space = false;
    for ch in lowered.trim().chars() {
        if ch.is_whitespace() {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out.trim().to_string()
}

/// `\p{M}` (combining marks) over the NFKD decomposition. Covers the mark
/// ranges of general categories Mn/Mc/Me that appear in decomposed text.
fn is_mark(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F |
        0x0483..=0x0489 |
        0x0591..=0x05C7 |
        0x0610..=0x061A | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06DC | 0x06DF..=0x06E4 | 0x06E7..=0x06E8 | 0x06EA..=0x06ED |
        0x0711 | 0x0730..=0x074A | 0x07A6..=0x07B0 | 0x07EB..=0x07F3 | 0x07FD |
        0x0816..=0x0819 | 0x081B..=0x0823 | 0x0825..=0x0827 | 0x0829..=0x082D |
        0x0859..=0x085B | 0x08D3..=0x08E1 | 0x08E3..=0x0902 |
        0x093A | 0x093C | 0x0941..=0x0948 | 0x094D | 0x0951..=0x0957 | 0x0962..=0x0963 |
        0x0981 | 0x09BC | 0x09C1..=0x09C4 | 0x09CD | 0x09E2..=0x09E3 |
        0x0A01..=0x0A02 | 0x0A3C | 0x0A41..=0x0A42 | 0x0A47..=0x0A48 | 0x0A4B..=0x0A4D | 0x0A51 | 0x0A70..=0x0A71 | 0x0A75 |
        0x0A81..=0x0A82 | 0x0ABC | 0x0AC1..=0x0AC5 | 0x0AC7..=0x0AC8 | 0x0ACD |
        0x0AE2..=0x0AE3 | 0x0B01 | 0x0B3C | 0x0B3F..=0x0B44 | 0x0B4B..=0x0B4D | 0x0B56..=0x0B57 | 0x0B62..=0x0B63 |
        0x0B82 | 0x0BC0 | 0x0BCD | 0x0BD7 | 0x0C00 | 0x0C3E..=0x0C40 | 0x0C46..=0x0C48 | 0x0C4A..=0x0C4D |
        0x0C55..=0x0C56 | 0x0C62..=0x0C63 | 0x0C81 | 0x0CBC | 0x0CBF..=0x0CC4 | 0x0CC6..=0x0CC8 | 0x0CCA..=0x0CCD | 0x0CD5..=0x0CD6 |
        0x0CE2..=0x0CE3 | 0x0D01..=0x0D02 | 0x0D3E..=0x0D40 | 0x0D46..=0x0D48 | 0x0D4A..=0x0D4C | 0x0D4D | 0x0D57 |
        0x0D62..=0x0D63 | 0x0D82 | 0x0DCA | 0x0DCF..=0x0DD1 | 0x0DD8..=0x0DDF | 0x0DF2..=0x0DF3 |
        0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E | 0x0EB1 | 0x0EB4..=0x0EBC | 0x0EC8..=0x0ECD |
        0x0F18..=0x0F19 | 0x0F35 | 0x0F37 | 0x0F39 | 0x0F3E..=0x0F3F | 0x0F71..=0x0F7E | 0x0F80..=0x0F84 | 0x0F86..=0x0F87 |
        0x0F8D..=0x0F97 | 0x0F99..=0x0FBC | 0x0FC6 |
        0x102B..=0x102C | 0x1031 | 0x1038 | 0x103B..=0x103C | 0x103F | 0x1056..=0x1057 | 0x1062..=0x1064 | 0x1067..=0x106D |
        0x1082 | 0x1085..=0x1086 | 0x108D | 0x109A..=0x109D | 0x135D..=0x135F |
        0x1712..=0x1714 | 0x1732..=0x1734 | 0x1752..=0x1753 | 0x1772..=0x1773 |
        0x17B4..=0x17B5 | 0x17B7..=0x17BD | 0x17C6 | 0x17C9..=0x17D3 | 0x17DD | 0x180B..=0x180D | 0x1885..=0x1886 | 0x18A9 |
        0x1920..=0x1922 | 0x1927..=0x1928 | 0x1932 | 0x1939..=0x193B | 0x1A17..=0x1A18 | 0x1A1B | 0x1A56 | 0x1A58..=0x1A5E | 0x1A60 | 0x1A62 | 0x1A65..=0x1A6C | 0x1A73..=0x1A7C | 0x1A7F |
        0x1AB0..=0x1AFF | 0x1B00..=0x1B03 | 0x1B34 | 0x1B36..=0x1B3A | 0x1B3C | 0x1B42 | 0x1B6B..=0x1B73 | 0x1B80..=0x1B81 | 0x1BA2..=0x1BA5 | 0x1BA8..=0x1BA9 | 0x1BAB..=0x1BAD | 0x1BE6 |
        0x1BE8..=0x1BE9 | 0x1BED | 0x1BEF..=0x1BF1 | 0x1C2C..=0x1C33 | 0x1C36..=0x1C37 | 0x1CD0..=0x1CD2 | 0x1CD4..=0x1CE0 | 0x1CE2..=0x1CE8 | 0x1CED | 0x1CF4 | 0x1CF8..=0x1CF9 |
        0x1DC0..=0x1DFF |
        0x20D0..=0x20DC | 0x20E1 | 0x20E5..=0x20F0 |
        0x2CEF..=0x2CF1 | 0x2D7F | 0x2DE0..=0x2DFF | 0x302A..=0x302D | 0x302F | 0x3099..=0x309A |
        0xA66F | 0xA674..=0xA67D | 0xA69E..=0xA69F | 0xA6F0..=0xA6F1 | 0xA802 | 0xA806 | 0xA80B |
        0xA825..=0xA826 | 0xA8C4 | 0xA8E0..=0xA8F1 | 0xA926..=0xA92D | 0xA947..=0xA951 | 0xA980..=0xA982 | 0xA9B3 | 0xA9B6..=0xA9B9 | 0xA9BC | 0xA9E5 |
        0xAA29..=0xAA2E | 0xAA31..=0xAA32 | 0xAA35..=0xAA36 | 0xAA43 | 0xAA4C | 0xAA7D | 0xAAB0 | 0xAAB2..=0xAAB4 | 0xAAB7..=0xAAB8 | 0xAABE..=0xAABF | 0xAAC1 |
        0xAAEC..=0xAAED | 0xAAF6 | 0xABE5 | 0xABE8 | 0xABED..=0xABEE |
        0xFB1E | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F |
        0x101FD | 0x102E0 | 0x10376..=0x1037A | 0x10A01..=0x10A03 | 0x10A05..=0x10A06 | 0x10A0C..=0x10A0F | 0x10A38..=0x10A3A | 0x10A3F |
        0x11000 | 0x11002 | 0x11038..=0x11046 | 0x1107F..=0x11081 | 0x110B3..=0x110B6 | 0x110B9..=0x110BA | 0x11100..=0x11102 | 0x11127..=0x1112B | 0x1112D..=0x11134 |
        0x11173 | 0x11180..=0x11181 | 0x111B6..=0x111BE | 0x111C9..=0x111CC | 0x1122F..=0x11231 | 0x11234 | 0x11236..=0x11237 | 0x112DF..=0x112E9 | 0x112F0..=0x112F1 |
        0x11302..=0x11303 | 0x1133F | 0x11341..=0x11344 | 0x11347..=0x11348 | 0x1134B..=0x1134D | 0x11357 | 0x11362..=0x11363 | 0x11366..=0x1136C | 0x11370..=0x11374 |
        0x114B1..=0x114B2 | 0x114B9..=0x114BB | 0x114BC..=0x114BD | 0x114BF..=0x114C0 | 0x114C2..=0x114C3 | 0x115AF..=0x115B1 | 0x115B8..=0x115BB | 0x115BC..=0x115BD |
        0x115BF..=0x115C0 | 0x115DC..=0x115DD | 0x11633..=0x1163A | 0x1163D | 0x1163F..=0x11640 | 0x116AB..=0x116AC | 0x116AE..=0x116AF | 0x116B6 | 0x116B7 |
        0x1171D..=0x1171F | 0x11722..=0x11725 | 0x11727..=0x1172B |
        0x16AF0..=0x16AF4 | 0x16B30..=0x16B36 | 0x16F51..=0x16F7E | 0x16F8F..=0x16F92 |
        0x1BC9D | 0x1BC9E | 0x1D165..=0x1D169 | 0x1D172..=0x1D182 | 0x1D185..=0x1D18B | 0x1D1AA..=0x1D1AD | 0x1D242..=0x1D244 |
        0x1E8D0..=0x1E8D6 |
        0xE0100..=0xE01EF
    )
}

fn strip_variation_selectors(s: &str) -> String {
    s.replace('\u{FE0F}', "")
}

fn classify(k: &str) -> Option<&'static str> {
    if !region_word().is_match(k) {
        return None;
    }
    if k.contains("africa") {
        return Some(AFRICA); // "Middle East & North Africa" counts as Africa
    }
    if k.contains("middle east") || west_asia_pat().is_match(k) {
        return Some(WEST_ASIA);
    }
    if non_eu_pat().is_match(k) {
        return Some(EUROPE_NON_EU);
    }
    if k.contains("europe") || eu_pat().is_match(k) {
        return Some(EU);
    }
    if k.contains("latin") || k.contains("caribbean") || k.contains("south america") || k.contains("central america") {
        return Some(LATIN_AMERICA);
    }
    if k.contains("north america") {
        return Some(NORTH_AMERICA);
    }
    if k.contains("america") {
        return Some(AMERICAS);
    }
    if southeast_asia_pat().is_match(k) {
        return Some(SOUTHEAST_ASIA);
    }
    if south_asia_pat().is_match(k) {
        return Some(SOUTH_ASIA);
    }
    if central_asia_pat().is_match(k) {
        return Some(CENTRAL_ASIA);
    }
    if north_asia_pat().is_match(k) {
        return Some(NORTH_ASIA);
    }
    if east_asia_pat().is_match(k) || k.contains("pacific") {
        return Some(EAST_ASIA);
    }
    if k.contains("oceania") || k.contains("australasia") {
        return Some(OCEANIA);
    }
    if k.contains("asia") {
        return Some(ASIA);
    }
    Some(OTHER_REGION)
}

/// The country table with the same caches as the Java original.
/// A cache lock that survives a panic elsewhere (the cache is only an optimisation).
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Countries {
    flags: HashMap<String, String>,
    // Behind their own locks: rows read flags while the engine is only read-locked.
    region_cache: Mutex<HashMap<String, Option<String>>>,
    flag_cache: Mutex<HashMap<String, Option<String>>>,
    blocked_decisions: HashMap<String, bool>,
    blocked_list: Vec<String>,
}

impl Countries {
    pub fn new() -> Self {
        let mut flags = HashMap::new();
        for part in FLAG_DATA.split(';') {
            let Some((code, names)) = part.split_once(':') else { continue };
            let flag = if code.len() == 2 && code.chars().all(|c| c.is_ascii_uppercase()) {
                regional_indicator(code)
            } else {
                code.to_string()
            };
            for name in names.split('|') {
                flags.insert(key(name), flag.clone());
            }
        }
        Countries {
            flags,
            region_cache: Mutex::new(HashMap::new()),
            flag_cache: Mutex::new(HashMap::new()),
            blocked_decisions: HashMap::new(),
            blocked_list: Vec::new(),
        }
    }

    /// The kind of region X shows for an account that hides its country, or
    /// `None` for a country. Cached, keyed by the stored text.
    pub fn region_kind(&self, country: &str) -> Option<String> {
        if country.is_empty() {
            return None;
        }
        if let Some(kind) = lock(&self.region_cache).get(country) {
            return kind.clone();
        }
        let k = key(country);
        let kind = if self.flags.contains_key(&k) || !region_word().is_match(&k) {
            None
        } else {
            classify(&k).map(|s| s.to_string())
        };
        let mut cache = lock(&self.region_cache);
        if cache.len() > 512 {
            cache.clear();
        }
        cache.insert(country.to_string(), kind.clone());
        kind
    }

    pub fn is_region(&self, country: &str) -> bool {
        self.region_kind(country).is_some()
    }

    /// The flag emoji for a country (or the EU flag for a European region).
    pub fn flag_for(&self, country: &str) -> Option<String> {
        if country.is_empty() {
            return None;
        }
        if let Some(f) = lock(&self.flag_cache).get(country) {
            return f.clone();
        }
        let mut flag = self.flags.get(&key(country)).cloned();
        if flag.is_none() && self.region_kind(country).as_deref() == Some(EU) {
            flag = Some("\u{1F1EA}\u{1F1FA}".to_string());
        }
        let mut cache = lock(&self.flag_cache);
        if cache.len() > 512 {
            cache.clear();
        }
        cache.insert(country.to_string(), flag.clone());
        flag
    }

    /// The blocked-countries setting: comma separated, trimmed, lowercased,
    /// variation selectors removed. Mirrors `Countries.parseList`.
    pub fn parse_list(raw: &str) -> Vec<String> {
        let mut list = Vec::new();
        for s in raw.split(',') {
            let s = strip_variation_selectors(&s.trim().to_lowercase());
            if !s.is_empty() {
                list.push(s);
            }
        }
        list
    }

    /// Whether a country is blocked, with the Java original's per-list cache.
    pub fn is_blocked(&mut self, country: &str, blocked: &[String]) -> bool {
        if country.is_empty() || blocked.is_empty() {
            return false;
        }
        if self.blocked_list.as_slice() != blocked {
            self.blocked_list = blocked.to_vec();
            self.blocked_decisions.clear();
        }
        if let Some(cached) = self.blocked_decisions.get(country) {
            return *cached;
        }
        let result = self.decide_blocked(country, blocked);
        if self.blocked_decisions.len() < 1024 {
            self.blocked_decisions.insert(country.to_string(), result);
        }
        result
    }

    fn decide_blocked(&mut self, country: &str, blocked: &[String]) -> bool {
        let c = strip_variation_selectors(country).trim().to_lowercase();
        if blocked.iter().any(|b| b == &c) {
            return true;
        }
        if let Some(flag) = self.flag_for(country) {
            let flag = strip_variation_selectors(&flag);
            if blocked.iter().any(|b| b == &flag) {
                return true;
            }
        }
        let Some(kind) = self.region_kind(country) else { return false };
        if blocked.iter().any(|b| b == &kind) {
            return true;
        }
        // "any region" (older setting) blocks hidden-country regions except Europe and the Americas.
        blocked.iter().any(|b| b == "any region")
            && kind != EU
            && kind != EUROPE_NON_EU
            && kind != LATIN_AMERICA
            && kind != NORTH_AMERICA
            && kind != AMERICAS
    }
}

/// Shared across the process: built once.
pub fn shared() -> &'static Mutex<Countries> {
    static SHARED: OnceLock<Mutex<Countries>> = OnceLock::new();
    SHARED.get_or_init(|| Mutex::new(Countries::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_flags() {
        let mut c = Countries::new();
        assert_eq!(flag_data_flag(&mut c, "Saudi Arabia"), Some("🇸🇦".to_string()));
        assert_eq!(flag_data_flag(&mut c, "Curaçao"), Some("🇨🇼".to_string()));
        assert_eq!(flag_data_flag(&mut c, "Türkiye"), Some("🇹🇷".to_string()));
        assert_eq!(flag_data_flag(&mut c, "not a place"), None);
    }

    fn flag_data_flag(c: &mut Countries, name: &str) -> Option<String> {
        c.flag_for(name)
    }

    #[test]
    fn region_kinds() {
        let c = Countries::new();
        assert_eq!(c.region_kind("South Asia").as_deref(), Some(SOUTH_ASIA));
        assert_eq!(c.region_kind("West Asia").as_deref(), Some(WEST_ASIA));
        assert_eq!(c.region_kind("Eastern Europe (Non-EU)").as_deref(), Some(EUROPE_NON_EU));
        assert_eq!(c.region_kind("Saudi Arabia"), None); // a country, not a region
        assert_eq!(c.region_kind("Mars"), None);
    }

    #[test]
    fn blocked_list() {
        let mut c = Countries::new();
        let blocked = Countries::parse_list("Israel, 🇻🇦, West Asia, any region");
        assert!(c.is_blocked("Israel", &blocked));
        assert!(c.is_blocked("Vatican City", &blocked)); // by flag emoji
        assert!(c.is_blocked("Middle East", &blocked)); // a region of that kind
        assert!(c.is_blocked("South Asia", &blocked)); // by region kind ("any region")
        assert!(!c.is_blocked("Syria", &blocked)); // a country: only its name or flag matches
        assert!(!c.is_blocked("France", &blocked)); // Europe is exempt from "any region"
        assert!(!c.is_blocked("Brazil", &blocked)); // Americas exempt too
    }
}
