use velox_core::{EntityType, Identifier, IdentifierType, ScreeningQuery, WatchlistEntity};

/// Lightweight deterministic SplitMix64 PRNG so synthetic datasets and benchmarks
/// are 100% reproducible with zero external RNG dependencies.
#[derive(Clone)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }

    fn pick<'a, T>(&mut self, slice: &'a [T]) -> &'a T {
        &slice[self.gen_range(slice.len())]
    }
}

const FIRST_NAMES: &[&str] = &[
    "Ivan", "Sergei", "Viktor", "Dmitri", "Alexei", "Mikhail", "Nikolai", "Oleg", "Andrei",
    "Vladimir", "Jürgen", "Wolfgang", "Lukas", "Stefan", "Matthias", "Günther", "Bärbel", "José",
    "Carlos", "María", "François", "Jean", "Luc", "René", "Hassan", "Ali", "Mohammed", "Tariq",
    "Karim", "Yusuf", "Omar", "Wei", "Jian", "Hao", "Mei", "Elena", "Natalia", "Tatiana", "Svetlana",
    "Katarina", "Mateo", "Marco", "Giovanni", "Pietro", "Henrik", "Soren", "Tomasz", "Piotr",
    "Marek", "Kamil",
];

const MIDDLE_NAMES: &[&str] = &[
    "Sergeevich", "Ivanovich", "Petrovich", "Vladimirovich", "Al", "Bin", "De", "Van", "Von",
    "Maria", "Karl", "Hans", "Jose", "Luis", "Ahmad", "Reza", "Hossain", "Nikolaevich",
];

const LAST_NAMES: &[&str] = &[
    "Petrov", "Ivanov", "Sokolov", "Volkov", "Morozov", "Lebedev", "Kuznetsov", "Popov", "Orlov",
    "Novikov", "Müller", "Schröder", "Böhm", "Weiß", "Krüger", "Jäger", "Schäfer", "Strauß",
    "García", "Rodríguez", "Martínez", "López", "Núñez", "Lefèvre", "Moreau", "Dubois", "Al-Mansoor",
    "Al-Harbi", "Al-Khatib", "Haddad", "Farouk", "Rahimi", "Hosseini", "Chen", "Zhang", "Wang",
    "Rossi", "Bianchi", "Conti", "Kowalski", "Nowak", "Wiśniewski", "Lindqvist", "Bergström",
    "Nikitin", "Fedorov", "Zaitsev", "Smirnov", "Bauer", "Vogel",
];

const ORG_PREFIXES: &[&str] = &[
    "Nordic", "Eurasia", "Meridian", "Volga", "Caspian", "Alpine", "Baltic", "Danube", "Atlas",
    "Horizon", "Vanguard", "Summit", "Orion", "Polaris", "Aegis", "Pacific", "Atlantic", "Levant",
    "Zenith", "Solstice", "Pinnacle", "Trident", "Sovereign", "Imperial", "Continental", "Delta",
    "Helios", "Kestrel", "Boreal", "Caledonia", "Mittel", "Rhein", "Süd", "Öst",
];

const ORG_CORES: &[&str] = &[
    "Energy", "Maritime", "Logistics", "Capital", "Holdings", "Trading", "Industrie", "Finanz",
    "Aviation", "Petrochem", "Minerals", "Shipping", "Metals", "Defense", "Systems", "Ventures",
    "Resources", "Bank", "Trust", "Commodities", "Exports", "Materials", "Engineering", "Telecom",
    "Infrastructure", "Textiles", "Machinery", "Chemicals",
];

const LEGAL_FORMS: &[&str] = &[
    "GmbH", "AG", "Ltd", "Limited", "Inc", "Corp", "S.A.", "S.r.l.", "B.V.", "LLC", "KG", "OG",
];

const VESSEL_PREFIXES: &[&str] = &["MV", "MT", "SS", "RV", "FV"];
const VESSEL_NAMES: &[&str] = &[
    "Horizon", "Star", "Neptune", "Aurora", "Borealis", "Poseidon", "Caspian", "Vanguard",
    "Enterprise", "Fortuna", "Osprey", "Albatross", "Trident", "Odyssey", "Valkyrie", "Tempest",
];

const COUNTRIES: &[&str] = &[
    "RU", "BY", "IR", "SY", "KP", "VE", "DE", "CH", "AT", "GB", "US", "FR", "IT", "NL", "AE", "CY",
    "PA", "CN", "TR", "SG", "HK", "ES", "PL", "UA",
];

/// Generate `count` realistic normalized `WatchlistEntity` records for testing & benchmarking.
pub fn generate_synthetic_entities(count: usize, seed: u64) -> Vec<WatchlistEntity> {
    let mut rng = SplitMix64::new(seed);
    let mut out = Vec::with_capacity(count);

    for i in 0..count {
        let roll = rng.gen_range(100);
        let source_list = if i % 3 == 0 { "UN" } else { "EU_FSF" };
        let id = format!("{source_list}-{:07}", i + 1);

        if roll < 65 {
            // Person
            let first = *rng.pick(FIRST_NAMES);
            let last = *rng.pick(LAST_NAMES);
            let has_middle = rng.gen_range(3) == 0;
            // Add subtle deterministic surname stem suffix at large scales so 100k entities
            // maintain realistic lexical diversity rather than colliding into only 2,500 names.
            let variant_tag = if count > 5_000 {
                let code = rng.gen_range(1000);
                format_surname_suffix(code)
            } else {
                String::new()
            };
            let full_last = format!("{last}{variant_tag}");
            let primary = if has_middle {
                let mid = *rng.pick(MIDDLE_NAMES);
                format!("{first} {mid} {full_last}")
            } else {
                format!("{first} {full_last}")
            };

            let mut aliases = Vec::new();
            if rng.gen_range(2) == 0 {
                aliases.push(format!("{full_last}, {first}"));
            }

            let birth_year = 1945 + rng.gen_range(58) as u16;
            let country = (*rng.pick(COUNTRIES)).to_string();
            let ident = Identifier::new(
                IdentifierType::Passport,
                format!("{}{:07}", country, 1_000_000 + i),
            );

            out.push(WatchlistEntity::new(
                id,
                source_list,
                EntityType::Person,
                primary,
                aliases,
                vec![birth_year],
                vec![country],
                vec![ident],
            ));
        } else if roll < 95 {
            // Organization
            let prefix = *rng.pick(ORG_PREFIXES);
            let core = *rng.pick(ORG_CORES);
            let legal = *rng.pick(LEGAL_FORMS);
            let qualifier = if count > 5_000 {
                format!(" {}", format_org_qualifier(rng.gen_range(2000)))
            } else {
                String::new()
            };
            let primary = format!("{prefix} {core}{qualifier} {legal}");

            let mut aliases = Vec::new();
            if rng.gen_range(3) == 0 {
                let alt_legal = *rng.pick(LEGAL_FORMS);
                aliases.push(format!("{prefix}{qualifier} {core} {alt_legal}"));
            }

            let country = (*rng.pick(COUNTRIES)).to_string();
            let bic = Identifier::bic(format!("VLX{country}XX{:04}", i % 10_000));

            out.push(WatchlistEntity::new(
                id,
                source_list,
                EntityType::Organization,
                primary,
                aliases,
                vec![],
                vec![country],
                vec![bic],
            ));
        } else {
            // Vessel
            let vpre = *rng.pick(VESSEL_PREFIXES);
            let v1 = *rng.pick(VESSEL_NAMES);
            let v2 = *rng.pick(VESSEL_NAMES);
            let num = (i % 99) + 1;
            let primary = format!("{vpre} {v1} {v2} {num}");
            let country = (*rng.pick(COUNTRIES)).to_string();
            let imo = Identifier::new(IdentifierType::Imo, format!("IMO{:07}", 9_000_000 + i));

            out.push(WatchlistEntity::new(
                id,
                source_list,
                EntityType::Vessel,
                primary,
                vec![format!("{v1} {v2} {num}")],
                vec![],
                vec![country],
                vec![imo],
            ));
        }
    }

    out
}

/// Generate `count` realistic screening queries against `entities`:
/// ~10% exact/reordered hits, ~10% fuzzy typo hits, ~5% identifier hits,
/// ~5% metadata-mismatched near-misses, and ~70% clean non-matching customers.
pub fn generate_benchmark_queries(
    entities: &[WatchlistEntity],
    count: usize,
    seed: u64,
) -> Vec<ScreeningQuery> {
    let mut rng = SplitMix64::new(seed ^ 0x55AA_F00D_1234_5678);
    let mut queries = Vec::with_capacity(count);

    for i in 0..count {
        let bucket = i % 100;
        if !entities.is_empty() && bucket < 10 {
            // Exact or token-reordered hit
            let e = rng.pick(entities);
            let name = if bucket % 2 == 0 {
                reorder_name(&e.primary_name)
            } else {
                e.primary_name.clone()
            };
            queries.push(ScreeningQuery {
                name,
                entity_type: Some(e.entity_type),
                birth_year: e.birth_years.first().copied(),
                country: e.countries.first().cloned(),
                identifier: None,
            });
        } else if !entities.is_empty() && bucket < 20 {
            // Fuzzy typo variant (1 character edit)
            let e = rng.pick(entities);
            let mutated = introduce_typo(&e.primary_name, &mut rng);
            queries.push(ScreeningQuery {
                name: mutated,
                entity_type: Some(e.entity_type),
                birth_year: e.birth_years.first().copied(),
                country: e.countries.first().cloned(),
                identifier: None,
            });
        } else if !entities.is_empty() && bucket < 25 {
            // Exact identifier override
            let e = rng.pick(entities);
            queries.push(ScreeningQuery {
                name: format!("Counterparty Ref {}", i),
                entity_type: None,
                birth_year: None,
                country: None,
                identifier: e.identifiers.first().map(|id| id.value.clone()),
            });
        } else if !entities.is_empty() && bucket < 30 {
            // Name match with conflicting metadata
            let e = rng.pick(entities);
            queries.push(ScreeningQuery {
                name: e.primary_name.clone(),
                entity_type: Some(e.entity_type),
                birth_year: e.birth_years.first().map(|y| y.saturating_add(17)),
                country: Some("ZZ".to_string()),
                identifier: None,
            });
        } else {
            // Clean non-matching customer (distinct surname space)
            let clean_first = ["Clara", "Julian", "Hannah", "Felix", "Sophie", "Liam", "Noah", "Maya"];
            let clean_last = [
                "Greenwood", "Whitaker", "Silverton", "Brookfield", "Ashford", "Clearwater",
                "Meadows", "Harrington",
            ];
            let f = *rng.pick(&clean_first);
            let l = *rng.pick(&clean_last);
            let tag = format_surname_suffix(rng.gen_range(10_000));
            queries.push(ScreeningQuery {
                name: format!("{f} {l}{tag}"),
                entity_type: Some(EntityType::Person),
                birth_year: Some(1960 + (i % 45) as u16),
                country: Some("US".to_string()),
                identifier: None,
            });
        }
    }

    queries
}

fn format_surname_suffix(code: usize) -> String {
    const SYLLABLES: &[&str] = &[
        "en", "ov", "in", "er", "an", "el", "or", "is", "ak", "uk", "al", "ar", "os", "es", "on",
        "at",
    ];
    let a = SYLLABLES[code % SYLLABLES.len()];
    let b = SYLLABLES[(code / SYLLABLES.len()) % SYLLABLES.len()];
    format!("{a}{b}")
}

fn format_org_qualifier(code: usize) -> String {
    const QUALS: &[&str] = &[
        "Alpha", "Beta", "Gamma", "North", "South", "East", "West", "Prime", "Core", "Apex",
        "Nova", "Vero", "Lumen", "Terra", "Aqua", "Aero", "Cora", "Vela", "Lyra", "Cygnus",
    ];
    let q = QUALS[code % QUALS.len()];
    let n = (code / QUALS.len()) + 1;
    format!("{q}{n}")
}

fn reorder_name(name: &str) -> String {
    let mut parts: Vec<&str> = name.split_whitespace().collect();
    if parts.len() >= 2 {
        parts.reverse();
    }
    parts.join(" ")
}

fn introduce_typo(name: &str, rng: &mut SplitMix64) -> String {
    let mut chars: Vec<char> = name.chars().collect();
    if chars.len() >= 4 {
        let idx = 1 + rng.gen_range(chars.len() - 2);
        if chars[idx].is_ascii_alphabetic() && chars[idx + 1].is_ascii_alphabetic() {
            chars.swap(idx, idx + 1);
        } else if chars[idx].is_ascii_alphabetic() {
            chars[idx] = if chars[idx] == 'e' { 'a' } else { 'e' };
        }
    }
    chars.into_iter().collect()
}
