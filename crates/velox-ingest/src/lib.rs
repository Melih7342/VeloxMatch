//! Ingestion parsers for public sanctions lists (EU Consolidated FSF CSV/XML
//! and UN Security Council Consolidated XML), synthetic fixture generation,
//! and lock-free `ArcSwap` watchlist snapshot management.

pub mod error;
pub mod eu_fsf;
pub mod snapshot;
pub mod synthetic;
pub mod un_xml;

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use velox_core::WatchlistEntity;

pub use error::IngestError;
pub use eu_fsf::{parse_eu_fsf_csv, parse_eu_fsf_xml};
pub use snapshot::{SnapshotMetadata, WatchlistSnapshot, WatchlistStore};
pub use synthetic::{generate_benchmark_queries, generate_synthetic_entities};
pub use un_xml::parse_un_consolidated_xml;

/// Automatically detect the sanctions list format (EU FSF CSV, EU FSF XML, or
/// UN Consolidated XML) and parse all entities into the unified `WatchlistEntity` schema.
pub fn load_watchlist_from_path(path: &Path) -> Result<Vec<WatchlistEntity>, IngestError> {
    let mut sniff_file = File::open(path)?;
    let mut head = vec![0u8; 4096];
    let n = sniff_file.read(&mut head)?;
    let preview = String::from_utf8_lossy(&head[..n]);
    let preview_lower = preview.to_ascii_lowercase();

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let is_xml = ext == "xml" || preview_lower.trim_start().starts_with('<');
    if is_xml {
        let file = File::open(path)?;
        let reader = BufReader::new(file);
        if preview_lower.contains("<consolidated_list")
            || preview_lower.contains("<individuals")
            || preview_lower.contains("<individual>")
        {
            return parse_un_consolidated_xml(reader);
        }
        if preview_lower.contains("<sanctionentity")
            || preview_lower.contains("<export")
            || preview_lower.contains("eu")
        {
            return parse_eu_fsf_xml(reader);
        }
        return Err(IngestError::UnsupportedFormat(path.display().to_string()));
    }

    if ext == "csv" || ext == "tsv" || ext == "txt" || preview.contains(';') || preview.contains(',')
    {
        let file = File::open(path)?;
        return parse_eu_fsf_csv(BufReader::new(file));
    }

    Err(IngestError::UnsupportedFormat(path.display().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use velox_core::{Decision, EntityType, ScreeningQuery, WatchlistIndex};

    #[test]
    fn parses_eu_fsf_semicolon_csv_and_groups_rows() {
        let csv_data = "\
Entity_LogicalId;Entity_EU_ReferenceNumber;Entity_SubjectType;NameAlias_WholeName;BirthDate_BirthDate;Citizenship_CountryIso2Code;Identification_TypeCode;Identification_Number
101;EU.101.1;person;Ivan Petrov;1975-04-12;RU;passport;RU-778899
101;EU.101.1;person;Petrov, Ivan Sergeevich;;;
102;EU.102.5;enterprise;Nordic Energy Trading GmbH;;CH;bic;NORDCHZZ
";
        let entities = parse_eu_fsf_csv(Cursor::new(csv_data)).unwrap();
        assert_eq!(entities.len(), 2);

        let p = &entities[0];
        assert_eq!(p.id, "101");
        assert_eq!(p.source_list, "EU_FSF");
        assert_eq!(p.entity_type, EntityType::Person);
        assert_eq!(p.primary_name, "Ivan Petrov");
        assert_eq!(p.aliases, vec!["Petrov, Ivan Sergeevich"]);
        assert_eq!(p.birth_years, vec![1975]);
        assert_eq!(p.countries, vec!["RU"]);
        assert_eq!(p.identifiers.len(), 1);

        let org = &entities[1];
        assert_eq!(org.entity_type, EntityType::Organization);
        assert_eq!(org.normalized_names[0].normalized, "nordic energy trading");
        assert_eq!(org.normalized_names[0].legal_forms, vec!["gmbh"]);
    }

    #[test]
    fn parses_eu_fsf_xml() {
        let xml_data = r#"<?xml version="1.0" encoding="UTF-8"?>
<export generationDate="2026-01-01T00:00:00">
  <sanctionEntity logicalId="500" euReferenceNumber="EU.500.10">
    <subjectType code="person"/>
    <nameAlias wholeName="Jürgen Müller"/>
    <nameAlias firstName="Juergen" lastName="Mueller"/>
    <birthdate birthdate="1969-11-02"/>
    <citizenship countryIso2Code="DE"/>
    <identification identificationTypeCode="passport" number="DE-445566"/>
  </sanctionEntity>
  <sanctionEntity logicalId="501" euReferenceNumber="EU.501.20">
    <subjectType code="enterprise"/>
    <nameAlias wholeName="Milano Tessuti S.r.l."/>
    <address countryIso2Code="IT"/>
    <identification identificationTypeCode="bic" number="MILAITMM"/>
  </sanctionEntity>
</export>"#;

        let entities = parse_eu_fsf_xml(Cursor::new(xml_data)).unwrap();
        assert_eq!(entities.len(), 2);
        assert_eq!(entities[0].id, "EU.500.10");
        assert_eq!(entities[0].birth_years, vec![1969]);
        assert_eq!(entities[0].countries, vec!["DE"]);
        assert_eq!(entities[1].normalized_names[0].normalized, "milano tessuti");
        assert_eq!(entities[1].normalized_names[0].legal_forms, vec!["srl"]);
    }

    #[test]
    fn parses_un_consolidated_xml() {
        let xml_data = r#"<?xml version="1.0" encoding="UTF-8"?>
<CONSOLIDATED_LIST>
  <INDIVIDUALS>
    <INDIVIDUAL>
      <DATAID>6908411</DATAID>
      <REFERENCE_NUMBER>QDi.001</REFERENCE_NUMBER>
      <FIRST_NAME>TAREK</FIRST_NAME>
      <SECOND_NAME>AL-MANSOOR</SECOND_NAME>
      <NATIONALITY><VALUE>Syrian Arab Republic</VALUE></NATIONALITY>
      <INDIVIDUAL_ALIAS><ALIAS_NAME>Al-Mansoor, Tariq</ALIAS_NAME></INDIVIDUAL_ALIAS>
      <INDIVIDUAL_DATE_OF_BIRTH><DATE>1972-03-15</DATE></INDIVIDUAL_DATE_OF_BIRTH>
      <INDIVIDUAL_DOCUMENT>
        <TYPE_OF_DOCUMENT>Passport</TYPE_OF_DOCUMENT>
        <NUMBER>SY-112233</NUMBER>
      </INDIVIDUAL_DOCUMENT>
    </INDIVIDUAL>
  </INDIVIDUALS>
  <ENTITIES>
    <ENTITY>
      <DATAID>6908999</DATAID>
      <REFERENCE_NUMBER>QDe.099</REFERENCE_NUMBER>
      <FIRST_NAME>HORIZON LOGISTICS S.A.</FIRST_NAME>
      <ENTITY_ALIAS><ALIAS_NAME>Horizon Logistics Ltd</ALIAS_NAME></ENTITY_ALIAS>
      <ENTITY_ADDRESS><COUNTRY>Iran</COUNTRY></ENTITY_ADDRESS>
    </ENTITY>
  </ENTITIES>
</CONSOLIDATED_LIST>"#;

        let entities = parse_un_consolidated_xml(Cursor::new(xml_data)).unwrap();
        assert_eq!(entities.len(), 2);
        assert_eq!(entities[0].id, "QDi.001");
        assert_eq!(entities[0].source_list, "UN");
        assert_eq!(entities[0].countries, vec!["SY"]);
        assert_eq!(entities[0].birth_years, vec![1972]);

        let idx = WatchlistIndex::build(entities);
        let res = idx.screen(
            &ScreeningQuery::new("Horizon Logistics GmbH")
                .with_entity_type(EntityType::Organization)
                .with_country("IR"),
        );
        assert_eq!(res.decision, Decision::Red);
        assert_eq!(res.matches[0].entity_id, "QDe.099");
    }

    #[test]
    fn arc_swap_store_hot_reloads_atomically() {
        let store = WatchlistStore::new_empty();
        assert_eq!(store.load().metadata.stats.entity_count, 0);

        let batch1 = generate_synthetic_entities(25, 42);
        let snap1 = store.swap_entities(batch1, "synthetic-25");
        assert_eq!(snap1.metadata.version, 1);
        assert_eq!(store.load().metadata.stats.entity_count, 25);

        let batch2 = generate_synthetic_entities(60, 99);
        let snap2 = store.swap_entities(batch2, "synthetic-60");
        assert_eq!(snap2.metadata.version, 2);
        assert_eq!(store.load().metadata.stats.entity_count, 60);
    }
}
