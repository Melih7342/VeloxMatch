use std::io::{BufRead, Read};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use rustc_hash::FxHashMap;
use velox_core::{
    EntityType, Identifier, IdentifierType, WatchlistEntity, normalize_country, parse_birth_year,
};

use crate::error::IngestError;

#[derive(Default)]
struct EntityAccumulator {
    id: String,
    entity_type: EntityType,
    names: Vec<String>,
    birth_years: Vec<u16>,
    countries: Vec<String>,
    identifiers: Vec<Identifier>,
}

impl EntityAccumulator {
    fn into_entity(self) -> Option<WatchlistEntity> {
        let mut names = self.names.into_iter().filter(|n| !n.trim().is_empty());
        let primary_name = names.next()?;
        let aliases: Vec<String> = names.collect();
        Some(WatchlistEntity::new(
            self.id,
            "EU_FSF",
            self.entity_type,
            primary_name,
            aliases,
            self.birth_years,
            self.countries,
            self.identifiers,
        ))
    }
}

/// Parse EU Consolidated Financial Sanctions CSV (semicolon-delimited official FSF export,
/// or comma-delimited flat watchlist CSV).
pub fn parse_eu_fsf_csv<R: Read>(mut reader: R) -> Result<Vec<WatchlistEntity>, IngestError> {
    let mut raw = String::new();
    reader.read_to_string(&mut raw)?;

    // Strip UTF-8 BOM if present.
    let content = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let first_line = content.lines().next().unwrap_or("");
    let delimiter = if first_line.matches(';').count() >= first_line.matches(',').count()
        && first_line.contains(';')
    {
        b';'
    } else {
        b','
    };

    let mut csv_reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(content.as_bytes());

    let headers: Vec<String> = csv_reader
        .headers()?
        .iter()
        .map(|h| h.trim().to_ascii_lowercase())
        .collect();

    let col = |candidates: &[&str]| -> Option<usize> {
        candidates
            .iter()
            .find_map(|cand| headers.iter().position(|h| h == cand))
    };

    let col_id = col(&[
        "entity_logicalid",
        "entity_eu_referencenumber",
        "logicalid",
        "id",
    ]);
    let col_type = col(&["entity_subjecttype", "subjecttype", "entity_type", "type"]);
    let col_whole_name = col(&["namealias_wholename", "wholename", "name", "primary_name"]);
    let col_first = col(&["namealias_firstname", "firstname"]);
    let col_middle = col(&["namealias_middlename", "middlename"]);
    let col_last = col(&["namealias_lastname", "lastname"]);
    let col_aliases = col(&["aliases", "alias"]);
    let col_dob = col(&["birthdate_birthdate", "birthdate", "dob", "birth_date"]);
    let col_birth_year = col(&["birthdate_year", "birth_year", "year"]);
    let col_cit_country = col(&[
        "citizenship_countryiso2code",
        "citizenship_countrydescription",
        "country",
        "country_code",
    ]);
    let col_addr_country = col(&["address_countryiso2code", "address_countrydescription"]);
    let col_id_num = col(&["identification_number", "identifier", "id_number"]);
    let col_id_type = col(&["identification_typecode", "identifier_type", "id_type"]);

    let mut order: Vec<String> = Vec::new();
    let mut map: FxHashMap<String, EntityAccumulator> = FxHashMap::default();

    for (row_idx, rec) in csv_reader.records().enumerate() {
        let record = rec?;
        let get = |idx: Option<usize>| -> &str {
            idx.and_then(|i| record.get(i)).map(str::trim).unwrap_or("")
        };

        let id = {
            let raw_id = get(col_id);
            if raw_id.is_empty() {
                format!("EU-CSV-{}", row_idx + 1)
            } else {
                raw_id.to_string()
            }
        };

        let acc = map.entry(id.clone()).or_insert_with(|| {
            order.push(id.clone());
            EntityAccumulator {
                id: id.clone(),
                ..Default::default()
            }
        });

        let raw_type = get(col_type);
        if !raw_type.is_empty()
            && acc.entity_type == EntityType::Unknown
            && let Ok(et) = raw_type.parse::<EntityType>()
        {
            acc.entity_type = et;
        }

        let whole = get(col_whole_name);
        if !whole.is_empty() {
            acc.names.push(whole.to_string());
        } else {
            let parts: Vec<&str> = [get(col_first), get(col_middle), get(col_last)]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect();
            if !parts.is_empty() {
                acc.names.push(parts.join(" "));
            }
        }

        let raw_aliases = get(col_aliases);
        if !raw_aliases.is_empty() {
            for alias in raw_aliases.split('|') {
                let trimmed = alias.trim();
                if !trimmed.is_empty() {
                    acc.names.push(trimmed.to_string());
                }
            }
        }

        if let Some(y) = parse_birth_year(get(col_dob)) {
            acc.birth_years.push(y);
        }
        if let Some(y) = parse_birth_year(get(col_birth_year)) {
            acc.birth_years.push(y);
        }

        if let Some(c) = normalize_country(get(col_cit_country)) {
            acc.countries.push(c);
        }
        if let Some(c) = normalize_country(get(col_addr_country)) {
            acc.countries.push(c);
        }

        let id_num = get(col_id_num);
        if !id_num.is_empty() {
            let id_type = IdentifierType::from_code(get(col_id_type));
            acc.identifiers.push(Identifier::new(id_type, id_num));
        }
    }

    let mut entities = Vec::with_capacity(order.len());
    for key in order {
        if let Some(acc) = map.remove(&key)
            && let Some(entity) = acc.into_entity()
        {
            entities.push(entity);
        }
    }
    Ok(entities)
}

/// Parse EU Consolidated Financial Sanctions XML (`<export><sanctionEntity ...>`).
pub fn parse_eu_fsf_xml<R: BufRead>(reader: R) -> Result<Vec<WatchlistEntity>, IngestError> {
    let mut xml = Reader::from_reader(reader);
    xml.config_mut().trim_text(true);

    let mut buf = Vec::with_capacity(4096);
    let mut entities = Vec::new();
    let mut current: Option<EntityAccumulator> = None;

    loop {
        buf.clear();
        match xml.read_event_into(&mut buf)? {
            Event::Start(ref e) => {
                let qname = e.name();
                let tag = local_name(qname.as_ref());
                if tag.eq_ignore_ascii_case("sanctionEntity") {
                    current = Some(start_eu_entity(e)?);
                } else if let Some(ref mut acc) = current {
                    process_eu_child(tag, e, acc)?;
                }
            }
            Event::Empty(ref e) => {
                let qname = e.name();
                let tag = local_name(qname.as_ref());
                if let Some(ref mut acc) = current {
                    process_eu_child(tag, e, acc)?;
                }
            }
            Event::End(ref e) => {
                let qname = e.name();
                let tag = local_name(qname.as_ref());
                if tag.eq_ignore_ascii_case("sanctionEntity")
                    && let Some(acc) = current.take()
                    && let Some(entity) = acc.into_entity()
                {
                    entities.push(entity);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }

    Ok(entities)
}

fn start_eu_entity(e: &BytesStart<'_>) -> Result<EntityAccumulator, IngestError> {
    let mut logical_id = String::new();
    let mut eu_ref = String::new();
    for attr in e.attributes() {
        let attr = attr?;
        let key = local_name(attr.key.as_ref());
        let val = attr.unescape_value()?;
        if key.eq_ignore_ascii_case("logicalId") {
            logical_id = val.into_owned();
        } else if key.eq_ignore_ascii_case("euReferenceNumber") {
            eu_ref = val.into_owned();
        }
    }
    let id = if !eu_ref.is_empty() {
        eu_ref
    } else if !logical_id.is_empty() {
        format!("EU-{logical_id}")
    } else {
        "EU-UNKNOWN".to_string()
    };
    Ok(EntityAccumulator {
        id,
        ..Default::default()
    })
}

fn process_eu_child(
    tag: &str,
    e: &BytesStart<'_>,
    acc: &mut EntityAccumulator,
) -> Result<(), IngestError> {
    if tag.eq_ignore_ascii_case("subjectType") {
        for attr in e.attributes() {
            let attr = attr?;
            let key = local_name(attr.key.as_ref());
            if key.eq_ignore_ascii_case("code") {
                let val = attr.unescape_value()?;
                if let Ok(et) = val.parse::<EntityType>() {
                    acc.entity_type = et;
                }
            }
        }
    } else if tag.eq_ignore_ascii_case("nameAlias") {
        let mut whole = String::new();
        let mut first = String::new();
        let mut middle = String::new();
        let mut last = String::new();
        for attr in e.attributes() {
            let attr = attr?;
            let key = local_name(attr.key.as_ref());
            let val = attr.unescape_value()?;
            if key.eq_ignore_ascii_case("wholeName") {
                whole = val.into_owned();
            } else if key.eq_ignore_ascii_case("firstName") {
                first = val.into_owned();
            } else if key.eq_ignore_ascii_case("middleName") {
                middle = val.into_owned();
            } else if key.eq_ignore_ascii_case("lastName") {
                last = val.into_owned();
            }
        }
        if !whole.trim().is_empty() {
            acc.names.push(whole.trim().to_string());
        } else {
            let parts: Vec<&str> = [first.trim(), middle.trim(), last.trim()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect();
            if !parts.is_empty() {
                acc.names.push(parts.join(" "));
            }
        }
    } else if tag.eq_ignore_ascii_case("birthdate") {
        for attr in e.attributes() {
            let attr = attr?;
            let key = local_name(attr.key.as_ref());
            if key.eq_ignore_ascii_case("birthdate") || key.eq_ignore_ascii_case("year") {
                let val = attr.unescape_value()?;
                if let Some(y) = parse_birth_year(&val) {
                    acc.birth_years.push(y);
                }
            }
        }
    } else if tag.eq_ignore_ascii_case("citizenship") || tag.eq_ignore_ascii_case("address") {
        for attr in e.attributes() {
            let attr = attr?;
            let key = local_name(attr.key.as_ref());
            if key.eq_ignore_ascii_case("countryIso2Code")
                || key.eq_ignore_ascii_case("countryDescription")
            {
                let val = attr.unescape_value()?;
                if let Some(code) = normalize_country(&val) {
                    acc.countries.push(code);
                }
            }
        }
    } else if tag.eq_ignore_ascii_case("identification") {
        let mut id_type = String::new();
        let mut number = String::new();
        for attr in e.attributes() {
            let attr = attr?;
            let key = local_name(attr.key.as_ref());
            let val = attr.unescape_value()?;
            if key.eq_ignore_ascii_case("identificationTypeCode")
                || key.eq_ignore_ascii_case("identificationTypeDescription")
            {
                if id_type.is_empty() {
                    id_type = val.into_owned();
                }
            } else if key.eq_ignore_ascii_case("number") {
                number = val.into_owned();
            }
        }
        if !number.trim().is_empty() {
            acc.identifiers
                .push(Identifier::new(IdentifierType::from_code(&id_type), number.trim()));
        }
    }
    Ok(())
}

fn local_name(raw: &[u8]) -> &str {
    let s = std::str::from_utf8(raw).unwrap_or("");
    match s.rsplit_once(':') {
        Some((_, local)) => local,
        None => s,
    }
}
