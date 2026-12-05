use unicode_normalization::UnicodeNormalization;

use crate::model::{EntityType, NormalizedName};

/// Canonical legal form tokens stripped from organization names into metadata.
const LEGAL_FORMS: &[&str] = &[
    "gmbh",
    "ag",
    "ltd",
    "limited",
    "inc",
    "incorporated",
    "corp",
    "corporation",
    "sa",
    "srl",
    "bv",
    "llc",
    "kg",
    "og",
    "plc",
    "nv",
    "spa",
    "sarl",
    "ooo",
    "zao",
    "pao",
    "pjsc",
    "jsc",
    "ug",
    "ohg",
    "gbr",
    "se",
    "kgaa",
    "llp",
    "lp",
    "ab",
    "as",
    "oy",
    "oyj",
    "sas",
    "snc",
    "lda",
    "sp",
    "zoo",
];

/// Legal forms that may appear dotted (`S.A.`, `S.r.l.`, `B.V.`, etc.).
/// When a chunk contains dots, removing dots yields a key checked against this table.
fn is_legal_form_token(token: &str) -> bool {
    LEGAL_FORMS.contains(&token)
}

/// Deterministic normalization pipeline applied identically to watchlist entries
/// at load time and incoming screening queries.
pub fn normalize_name(raw: &str, entity_type: Option<EntityType>) -> NormalizedName {
    let folded = transliterate_and_fold(raw);
    let strip_legal = matches!(
        entity_type,
        None | Some(EntityType::Organization) | Some(EntityType::Unknown)
    );

    let (raw_tokens, had_amp) = tokenize_preserving_dotted_abbrevs(&folded);

    let mut tokens = Vec::with_capacity(raw_tokens.len());
    let mut legal_forms = Vec::new();

    if strip_legal {
        // First pass: identify standard legal forms.
        let mut flags = vec![false; raw_tokens.len()];
        for (i, tok) in raw_tokens.iter().enumerate() {
            if is_legal_form_token(tok) {
                flags[i] = true;
            }
        }
        // Handle compound German/European forms like "GmbH & Co. KG" where "co" sits
        // next to another legal form or follows an ampersand with a legal form.
        let any_legal = flags.iter().any(|&f| f);
        if any_legal {
            for (i, tok) in raw_tokens.iter().enumerate() {
                if tok == "co" {
                    let prev_legal = i > 0 && flags[i - 1];
                    let next_legal = i + 1 < raw_tokens.len() && flags[i + 1];
                    if prev_legal || next_legal || had_amp {
                        flags[i] = true;
                    }
                }
            }
        }

        // Never strip ALL tokens (protect names that consist solely of legal-like tokens).
        let remaining_count = flags.iter().filter(|&&is_legal| !is_legal).count();
        if remaining_count > 0 {
            for (tok, is_legal) in raw_tokens.into_iter().zip(flags) {
                if is_legal {
                    legal_forms.push(tok);
                } else {
                    tokens.push(tok);
                }
            }
        } else {
            tokens = raw_tokens;
        }
    } else {
        tokens = raw_tokens;
    }

    let normalized = tokens.join(" ");
    let mut sorted = tokens.clone();
    sorted.sort_unstable();
    let sorted_tokens = sorted.join(" ");

    NormalizedName {
        original: raw.to_string(),
        normalized,
        sorted_tokens,
        tokens,
        legal_forms,
    }
}

/// Normalize an identifier (BIC, Passport, Tax ID, etc.) for exact matching:
/// ASCII uppercase alphanumeric only, stripping spaces, dashes, dots, and slashes.
pub fn normalize_identifier(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Normalize a country code or common country name to ISO-3166 alpha-2 uppercase.
pub fn normalize_country(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() == 2 && trimmed.chars().all(|c| c.is_ascii_alphabetic()) {
        return Some(trimmed.to_ascii_uppercase());
    }
    let lower = trimmed.to_ascii_lowercase();
    let code = match lower.as_str() {
        "afghanistan" => "AF",
        "albania" => "AL",
        "algeria" => "DZ",
        "argentina" => "AR",
        "armenia" => "AM",
        "australia" => "AU",
        "austria" | "oesterreich" | "österreich" => "AT",
        "azerbaijan" => "AZ",
        "bahrain" => "BH",
        "belarus" | "byelorussia" => "BY",
        "belgium" => "BE",
        "bosnia and herzegovina" => "BA",
        "brazil" => "BR",
        "bulgaria" => "BG",
        "canada" => "CA",
        "central african republic" => "CF",
        "china" | "people's republic of china" => "CN",
        "colombia" => "CO",
        "democratic republic of the congo" | "dr congo" | "drc" => "CD",
        "croatia" => "HR",
        "cuba" => "CU",
        "cyprus" => "CY",
        "czechia" | "czech republic" => "CZ",
        "denmark" => "DK",
        "egypt" => "EG",
        "eritrea" => "ER",
        "estonia" => "EE",
        "finland" => "FI",
        "france" => "FR",
        "georgia" => "GE",
        "germany" | "deutschland" | "deu" => "DE",
        "greece" => "GR",
        "guinea" => "GN",
        "guinea-bissau" => "GW",
        "haiti" => "HT",
        "hong kong" => "HK",
        "hungary" => "HU",
        "india" => "IN",
        "indonesia" => "ID",
        "iran" | "iran (islamic republic of)" | "islamic republic of iran" | "irn" => "IR",
        "iraq" | "irq" => "IQ",
        "ireland" => "IE",
        "israel" => "IL",
        "italy" | "italia" | "ita" => "IT",
        "japan" => "JP",
        "jordan" => "JO",
        "kazakhstan" => "KZ",
        "north korea"
        | "democratic people's republic of korea"
        | "dprk"
        | "korea, democratic people's republic of"
        | "prk" => "KP",
        "south korea" | "republic of korea" => "KR",
        "kuwait" => "KW",
        "kyrgyzstan" => "KG",
        "latvia" => "LV",
        "lebanon" => "LB",
        "libya" | "libyan arab jamahiriya" => "LY",
        "liechtenstein" => "LI",
        "lithuania" => "LT",
        "luxembourg" => "LU",
        "mali" => "ML",
        "malta" => "MT",
        "mexico" => "MX",
        "moldova" | "republic of moldova" => "MD",
        "monaco" => "MC",
        "montenegro" => "ME",
        "morocco" => "MA",
        "myanmar" | "burma" => "MM",
        "netherlands" | "the netherlands" | "nld" => "NL",
        "new zealand" => "NZ",
        "nicaragua" => "NI",
        "nigeria" => "NG",
        "norway" => "NO",
        "oman" => "OM",
        "pakistan" => "PK",
        "panama" => "PA",
        "poland" => "PL",
        "portugal" => "PT",
        "qatar" => "QA",
        "romania" => "RO",
        "russia" | "russian federation" | "rus" => "RU",
        "saudi arabia" => "SA",
        "serbia" => "RS",
        "singapore" => "SG",
        "slovakia" => "SK",
        "slovenia" => "SI",
        "somalia" => "SO",
        "south africa" => "ZA",
        "south sudan" => "SS",
        "spain" | "espana" | "españa" | "esp" => "ES",
        "sudan" => "SD",
        "sweden" => "SE",
        "switzerland" | "schweiz" | "che" => "CH",
        "syria" | "syrian arab republic" | "syr" => "SY",
        "tajikistan" => "TJ",
        "thailand" => "TH",
        "tunisia" => "TN",
        "turkey" | "türkiye" | "turkiye" => "TR",
        "turkmenistan" => "TM",
        "ukraine" | "ukr" => "UA",
        "united arab emirates" | "uae" | "are" => "AE",
        "united kingdom" | "uk" | "great britain" | "gbr" => "GB",
        "united states" | "united states of america" | "usa" => "US",
        "uzbekistan" => "UZ",
        "venezuela" | "venezuela (bolivarian republic of)" => "VE",
        "vietnam" | "viet nam" => "VN",
        "yemen" => "YE",
        "zimbabwe" => "ZW",
        _ => return None,
    };
    Some(code.to_string())
}

/// Extract a 4-digit birth year from common date formats:
/// `YYYY-MM-DD`, `YYYY/MM/DD`, `DD.MM.YYYY`, `DD/MM/YYYY`, or `YYYY`.
pub fn parse_birth_year(raw: &str) -> Option<u16> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Try direct 4-digit year first
    if trimmed.len() == 4
        && let Ok(y) = trimmed.parse::<u16>()
        && (1850..=2100).contains(&y)
    {
        return Some(y);
    }

    // Try leading 4 digits (e.g. YYYY-MM-DD, YYYY/MM/DD, YYYY-MM)
    if trimmed.len() >= 4
        && trimmed.as_bytes()[..4].iter().all(|b| b.is_ascii_digit())
        && let Ok(y) = trimmed[..4].parse::<u16>()
        && (1850..=2100).contains(&y)
    {
        return Some(y);
    }

    // Try trailing 4 digits (e.g. DD.MM.YYYY or DD/MM/YYYY)
    if trimmed.len() >= 4 {
        let tail = &trimmed[trimmed.len() - 4..];
        if tail.as_bytes().iter().all(|b| b.is_ascii_digit())
            && let Ok(y) = tail.parse::<u16>()
            && (1850..=2100).contains(&y)
        {
            return Some(y);
        }
    }

    // Fallback: scan for any 4-digit sequence in plausible birth year range
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    while i + 4 <= bytes.len() {
        if bytes[i..i + 4].iter().all(|b| b.is_ascii_digit()) {
            let prev_digit = i > 0 && bytes[i - 1].is_ascii_digit();
            let next_digit = i + 4 < bytes.len() && bytes[i + 4].is_ascii_digit();
            if !prev_digit
                && !next_digit
                && let Ok(s) = std::str::from_utf8(&bytes[i..i + 4])
                && let Ok(y) = s.parse::<u16>()
                && (1850..=2100).contains(&y)
            {
                return Some(y);
            }
        }
        i += 1;
    }

    None
}

/// Apply Unicode NFC -> explicit European/Cyrillic transliteration -> NFD diacritic stripping
/// and ASCII lowercasing, while retaining dots and ampersands for legal-form tokenization.
fn transliterate_and_fold(raw: &str) -> String {
    // Fast path for pure ASCII inputs (extremely common in batch queries & benchmarks)
    if raw.is_ascii() {
        return raw.to_ascii_lowercase();
    }

    let mut out = String::with_capacity(raw.len() + 8);
    // NFC ensures decomposed umlauts (u + U+0308) become precomposed (ü) so
    // German transliteration is 100% deterministic regardless of input encoding.
    for ch in raw.nfc() {
        match ch {
            // German umlauts & eszett
            'Ä' | 'ä' => out.push_str("ae"),
            'Ö' | 'ö' => out.push_str("oe"),
            'Ü' | 'ü' => out.push_str("ue"),
            'ß' | 'ẞ' => out.push_str("ss"),
            // Additional European ligatures & special Latin letters
            'Æ' | 'æ' => out.push_str("ae"),
            'Œ' | 'œ' => out.push_str("oe"),
            'Ø' | 'ø' => out.push('o'),
            'Ł' | 'ł' => out.push('l'),
            'Đ' | 'đ' | 'Ð' | 'ð' => out.push('d'),
            'Þ' | 'þ' => out.push_str("th"),
            'İ' | 'ı' => out.push('i'),
            // Basic Cyrillic transliteration (useful for EU/UN sanctions lists)
            'А' | 'а' => out.push('a'),
            'Б' | 'б' => out.push('b'),
            'В' | 'в' => out.push('v'),
            'Г' | 'г' => out.push('g'),
            'Д' | 'д' => out.push('d'),
            'Е' | 'е' => out.push('e'),
            'Ё' | 'ё' => out.push_str("yo"),
            'Ж' | 'ж' => out.push_str("zh"),
            'З' | 'з' => out.push('z'),
            'И' | 'и' | 'І' | 'і' => out.push('i'),
            'Й' | 'й' => out.push('y'),
            'К' | 'к' => out.push('k'),
            'Л' | 'л' => out.push('l'),
            'М' | 'м' => out.push('m'),
            'Н' | 'н' => out.push('n'),
            'О' | 'о' => out.push('o'),
            'П' | 'п' => out.push('p'),
            'Р' | 'р' => out.push('r'),
            'С' | 'с' => out.push('s'),
            'Т' | 'т' => out.push('t'),
            'У' | 'у' => out.push('u'),
            'Ф' | 'ф' => out.push('f'),
            'Х' | 'х' => out.push_str("kh"),
            'Ц' | 'ц' => out.push_str("ts"),
            'Ч' | 'ч' => out.push_str("ch"),
            'Ш' | 'ш' => out.push_str("sh"),
            'Щ' | 'щ' => out.push_str("shch"),
            'Ъ' | 'ъ' | 'Ь' | 'ь' => {}
            'Ы' | 'ы' => out.push('y'),
            'Э' | 'э' => out.push('e'),
            'Ю' | 'ю' => out.push_str("yu"),
            'Я' | 'я' => out.push_str("ya"),
            c if c.is_ascii() => out.push(c.to_ascii_lowercase()),
            other => {
                // NFD decompose remaining Latin accented characters (e.g., José -> jose,
                // François -> francois, Łukasz -> lukasz) and drop combining marks.
                for d in other.nfd() {
                    if d.is_ascii() {
                        out.push(d.to_ascii_lowercase());
                    }
                }
            }
        }
    }
    out
}

/// Tokenize ASCII-folded lowercase text while preserving dotted legal abbreviations
/// like `s.a.`, `s.r.l.`, `b.v.`, `l.l.c.` as single tokens so legal-form stripping
/// recognizes them cleanly, and stripping all remaining punctuation.
fn tokenize_preserving_dotted_abbrevs(folded: &str) -> (Vec<String>, bool) {
    let had_amp = folded.contains('&');
    let mut tokens = Vec::new();

    // Split on whitespace and major separators except '.' and '\''.
    // Apostrophes inside words (e.g. O'Connor -> oconnor) collapse cleanly;
    // hyphens and slashes separate tokens (e.g. Al-Qaida -> al qaida, Hans-Peter -> hans peter).
    for raw_part in folded.split(|c: char| {
        c.is_ascii_whitespace()
            || matches!(
                c,
                ',' | ';'
                    | ':'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '/'
                    | '\\'
                    | '-'
                    | '_'
                    | '"'
                    | '&'
                    | '|'
                    | '!'
                    | '?'
                    | '+'
                    | '*'
                    | '='
                    | '<'
                    | '>'
                    | '@'
                    | '#'
                    | '$'
                    | '%'
                    | '^'
                    | '~'
            )
    }) {
        if raw_part.is_empty() {
            continue;
        }

        if raw_part.contains('.') {
            // Check if collapsing dots yields a recognized legal abbreviation (e.g. s.r.l., s.a., b.v., co.)
            let collapsed: String = raw_part
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect();
            if !collapsed.is_empty() && (is_legal_form_token(&collapsed) || collapsed == "co") {
                tokens.push(collapsed);
                continue;
            }
            // Otherwise split on dots so e.g. "j.smith" becomes ["j", "smith"].
            for sub in raw_part.split('.') {
                let clean: String = sub
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .collect();
                if !clean.is_empty() {
                    tokens.push(clean);
                }
            }
        } else {
            let clean: String = raw_part
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect();
            if !clean.is_empty() {
                tokens.push(clean);
            }
        }
    }

    (tokens, had_amp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transliterates_german_umlauts_and_eszett() {
        let norm = normalize_name("Müller-Strauß, Jörg-Ägidius", Some(EntityType::Person));
        assert_eq!(norm.normalized, "mueller strauss joerg aegidius");
        assert_eq!(norm.sorted_tokens, "aegidius joerg mueller strauss");
        assert!(norm.legal_forms.is_empty());

        // Decomposed Unicode (NFD u + combining diaeresis) produces identical output
        let nfd_mueller = "Mu\u{0308}ller";
        let norm_nfd = normalize_name(nfd_mueller, Some(EntityType::Person));
        let norm_nfc = normalize_name("Müller", Some(EntityType::Person));
        assert_eq!(norm_nfd.normalized, "mueller");
        assert_eq!(norm_nfd.normalized, norm_nfc.normalized);
    }

    #[test]
    fn folds_diacritics_and_accents() {
        let jose = normalize_name("José García-Núñez", Some(EntityType::Person));
        assert_eq!(jose.normalized, "jose garcia nunez");

        let francois = normalize_name("François Çelik", Some(EntityType::Person));
        assert_eq!(francois.normalized, "francois celik");
    }

    #[test]
    fn transliterates_cyrillic() {
        let ru = normalize_name("Иван Петров", Some(EntityType::Person));
        assert_eq!(ru.normalized, "ivan petrov");
        assert_eq!(ru.sorted_tokens, "ivan petrov");
    }

    #[test]
    fn token_reordering_produces_identical_sorted_tokens() {
        let a = normalize_name("Petrov, Ivan", Some(EntityType::Person));
        let b = normalize_name("Ivan Petrov", Some(EntityType::Person));
        assert_eq!(a.normalized, "petrov ivan");
        assert_eq!(b.normalized, "ivan petrov");
        assert_eq!(a.sorted_tokens, b.sorted_tokens);
        assert_eq!(a.sorted_tokens, "ivan petrov");
    }

    #[test]
    fn strips_organization_legal_forms_into_metadata() {
        let cases = [
            ("Velox Trading GmbH", "velox trading", vec!["gmbh"]),
            ("Alpine Holdings AG", "alpine holdings", vec!["ag"]),
            ("Global Maritime Ltd.", "global maritime", vec!["ltd"]),
            ("Global Maritime Limited", "global maritime", vec!["limited"]),
            ("Horizon Capital Inc.", "horizon capital", vec!["inc"]),
            ("Meridian Corp.", "meridian", vec!["corp"]),
            ("Banco Sol S.A.", "banco sol", vec!["sa"]),
            ("Milano Tessuti S.r.l.", "milano tessuti", vec!["srl"]),
            ("Rotterdam Logistics B.V.", "rotterdam logistics", vec!["bv"]),
            ("Atlas Energy LLC", "atlas energy", vec!["llc"]),
            ("Bauer Industrie KG", "bauer industrie", vec!["kg"]),
            ("Wien Handel OG", "wien handel", vec!["og"]),
            (
                "Schmidt Maschinenbau GmbH & Co. KG",
                "schmidt maschinenbau",
                vec!["gmbh", "co", "kg"],
            ),
        ];

        for (raw, expected_norm, expected_legal) in cases {
            let norm = normalize_name(raw, Some(EntityType::Organization));
            assert_eq!(norm.normalized, expected_norm, "failed for '{raw}'");
            assert_eq!(norm.legal_forms, expected_legal, "legal forms failed for '{raw}'");
        }
    }

    #[test]
    fn does_not_strip_legal_forms_for_persons() {
        let norm = normalize_name("Agnes Og", Some(EntityType::Person));
        assert_eq!(norm.normalized, "agnes og");
        assert!(norm.legal_forms.is_empty());
    }

    #[test]
    fn does_not_empty_name_if_only_legal_tokens() {
        let norm = normalize_name("GmbH", Some(EntityType::Organization));
        assert_eq!(norm.normalized, "gmbh");
        assert!(norm.legal_forms.is_empty());
    }

    #[test]
    fn normalizes_identifiers_and_dates() {
        assert_eq!(normalize_identifier("deut-de ff 500"), "DEUTDEFF500");
        assert_eq!(parse_birth_year("1978-05-14"), Some(1978));
        assert_eq!(parse_birth_year("14.05.1978"), Some(1978));
        assert_eq!(parse_birth_year("1978"), Some(1978));
        assert_eq!(parse_birth_year("invalid"), None);
        assert_eq!(normalize_country("de"), Some("DE".to_string()));
        assert_eq!(normalize_country("Russian Federation"), Some("RU".to_string()));
    }
}
