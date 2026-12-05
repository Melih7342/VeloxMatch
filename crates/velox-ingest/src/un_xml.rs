use std::io::BufRead;

use quick_xml::Reader;
use quick_xml::events::Event;
use velox_core::{
    EntityType, Identifier, IdentifierType, WatchlistEntity, normalize_country, parse_birth_year,
};

use crate::error::IngestError;

#[derive(Default)]
struct UnRecord {
    entity_type: EntityType,
    data_id: String,
    reference_number: String,
    first_name: String,
    second_name: String,
    third_name: String,
    fourth_name: String,
    aliases: Vec<String>,
    birth_years: Vec<u16>,
    countries: Vec<String>,
    identifiers: Vec<Identifier>,
    pending_doc_type: String,
    pending_doc_number: String,
}

impl UnRecord {
    fn into_entity(self) -> Option<WatchlistEntity> {
        let parts: Vec<&str> = [
            self.first_name.trim(),
            self.second_name.trim(),
            self.third_name.trim(),
            self.fourth_name.trim(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();

        let primary_name = if !parts.is_empty() {
            parts.join(" ")
        } else {
            self.aliases.first()?.clone()
        };

        let id = if !self.reference_number.trim().is_empty() {
            self.reference_number.trim().to_string()
        } else if !self.data_id.trim().is_empty() {
            format!("UN-{}", self.data_id.trim())
        } else {
            "UN-UNKNOWN".to_string()
        };

        Some(WatchlistEntity::new(
            id,
            "UN",
            self.entity_type,
            primary_name,
            self.aliases,
            self.birth_years,
            self.countries,
            self.identifiers,
        ))
    }
}

/// Parse UN Security Council Consolidated Sanctions List XML (`<CONSOLIDATED_LIST>`).
pub fn parse_un_consolidated_xml<R: BufRead>(reader: R) -> Result<Vec<WatchlistEntity>, IngestError> {
    let mut xml = Reader::from_reader(reader);
    xml.config_mut().trim_text(true);

    let mut buf = Vec::with_capacity(4096);
    let mut entities = Vec::new();
    let mut stack: Vec<String> = Vec::with_capacity(8);
    let mut current: Option<UnRecord> = None;

    loop {
        buf.clear();
        match xml.read_event_into(&mut buf)? {
            Event::Start(ref e) => {
                let tag = local_name(e.name().as_ref()).to_ascii_uppercase();
                if tag == "INDIVIDUAL" {
                    current = Some(UnRecord {
                        entity_type: EntityType::Person,
                        ..Default::default()
                    });
                } else if tag == "ENTITY" {
                    current = Some(UnRecord {
                        entity_type: EntityType::Organization,
                        ..Default::default()
                    });
                } else if (tag == "INDIVIDUAL_DOCUMENT" || tag == "ENTITY_DOCUMENT")
                    && let Some(ref mut rec) = current
                {
                    rec.pending_doc_type.clear();
                    rec.pending_doc_number.clear();
                }
                stack.push(tag);
            }
            Event::Text(ref e) => {
                if let Some(ref mut rec) = current {
                    let text = e.unescape()?.into_owned();
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let leaf = stack.last().map(String::as_str).unwrap_or("");
                    let parent = if stack.len() >= 2 {
                        stack[stack.len() - 2].as_str()
                    } else {
                        ""
                    };

                    match (parent, leaf) {
                        ("INDIVIDUAL" | "ENTITY", "DATAID") => rec.data_id = trimmed.to_string(),
                        ("INDIVIDUAL" | "ENTITY", "REFERENCE_NUMBER") => {
                            rec.reference_number = trimmed.to_string()
                        }
                        ("INDIVIDUAL" | "ENTITY", "FIRST_NAME") => {
                            rec.first_name = trimmed.to_string()
                        }
                        ("INDIVIDUAL" | "ENTITY", "SECOND_NAME") => {
                            rec.second_name = trimmed.to_string()
                        }
                        ("INDIVIDUAL" | "ENTITY", "THIRD_NAME") => {
                            rec.third_name = trimmed.to_string()
                        }
                        ("INDIVIDUAL" | "ENTITY", "FOURTH_NAME") => {
                            rec.fourth_name = trimmed.to_string()
                        }
                        ("INDIVIDUAL_ALIAS" | "ENTITY_ALIAS", "ALIAS_NAME") => {
                            rec.aliases.push(trimmed.to_string());
                        }
                        ("INDIVIDUAL_DATE_OF_BIRTH", "DATE" | "YEAR" | "FROM_YEAR" | "TO_YEAR") => {
                            if let Some(y) = parse_birth_year(trimmed) {
                                rec.birth_years.push(y);
                            }
                        }
                        ("NATIONALITY", "VALUE")
                        | ("INDIVIDUAL_ADDRESS" | "ENTITY_ADDRESS", "COUNTRY")
                        | ("INDIVIDUAL_DOCUMENT", "ISSUING_COUNTRY") => {
                            if let Some(code) = normalize_country(trimmed) {
                                rec.countries.push(code);
                            }
                        }
                        ("INDIVIDUAL_DOCUMENT" | "ENTITY_DOCUMENT", "TYPE_OF_DOCUMENT") => {
                            rec.pending_doc_type = trimmed.to_string();
                        }
                        ("INDIVIDUAL_DOCUMENT" | "ENTITY_DOCUMENT", "NUMBER") => {
                            rec.pending_doc_number = trimmed.to_string();
                        }
                        _ => {}
                    }
                }
            }
            Event::End(ref e) => {
                let tag = local_name(e.name().as_ref()).to_ascii_uppercase();
                if (tag == "INDIVIDUAL_DOCUMENT" || tag == "ENTITY_DOCUMENT")
                    && let Some(ref mut rec) = current
                    && !rec.pending_doc_number.is_empty()
                {
                    let id_type = IdentifierType::from_code(&rec.pending_doc_type);
                    rec.identifiers
                        .push(Identifier::new(id_type, rec.pending_doc_number.clone()));
                    rec.pending_doc_type.clear();
                    rec.pending_doc_number.clear();
                } else if (tag == "INDIVIDUAL" || tag == "ENTITY")
                    && let Some(rec) = current.take()
                    && let Some(entity) = rec.into_entity()
                {
                    entities.push(entity);
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
    }

    Ok(entities)
}

fn local_name(raw: &[u8]) -> &str {
    let s = std::str::from_utf8(raw).unwrap_or("");
    match s.rsplit_once(':') {
        Some((_, local)) => local,
        None => s,
    }
}
