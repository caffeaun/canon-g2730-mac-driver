//! Canon IVEC commands (XML over the USB printer port).
//!
//! The XML templates are copied verbatim from Canon's own Linux driver
//! library (`libcnbpcnclapicom2.so` in cnijfilter2-source-6.81-1).
//! Only read-only queries live here until the wire framing is confirmed
//! against the printer.

use std::fmt;

const NS_IVEC: &str = "http://www.canon.com/ns/cmd/2008/07/common/";

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Service {
    Device,
    Maintenance,
    Print,
}

impl fmt::Display for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Service::Device => "device",
            Service::Maintenance => "maintenance",
            Service::Print => "print",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Query {
    /// GetCapability: what the printer supports.
    Capability,
    /// GetStatus: current state.
    Status,
    /// GetConfiguration: current settings (device and print only).
    Configuration,
}

impl Query {
    fn operation(self) -> &'static str {
        match self {
            Query::Capability => "GetCapability",
            Query::Status => "GetStatus",
            Query::Configuration => "GetConfiguration",
        }
    }
}

/// A read-only IVEC query, byte-identical to Canon's template.
pub fn query(q: Query, service: Service) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents>\
         <ivec:operation>{}</ivec:operation><ivec:param_set servicetype=\"{service}\"></ivec:param_set>\
         </ivec:contents></cmd>",
        q.operation()
    )
}

const NS_VCN: &str = "http://www.canon.com/ns/cmd/2008/07/canon/";

/// Job ID Canon's maintenance filter (cmdtocanonij3) uses.
pub const MAINTENANCE_JOB_ID: &str = "00000002";

/// StartJob, full form — Canon's template with job description and host
/// environment (what `CNCL_MakeCommand_StartJob3_Maintenance` fills in).
pub fn start_job_full(service: Service, job_id: &str, job_description: &str, host_env: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\" xmlns:vcn=\"{NS_VCN}\">\
         <ivec:contents><ivec:operation>StartJob</ivec:operation><ivec:param_set servicetype=\"{service}\">\
         <ivec:jobID>{job_id}</ivec:jobID><ivec:bidi>1</ivec:bidi><ivec:jobname/><ivec:username/>\
         <ivec:computername/><ivec:job_description><![CDATA[{job_description}]]></ivec:job_description>\
         <vcn:host_environment>{host_env}</vcn:host_environment></ivec:param_set></ivec:contents></cmd>"
    )
}

/// SetJobConfiguration for a maintenance job — Canon's template with the
/// jobID and datetime (`YYYYMMDDHHMMSS`) parameters.
pub fn set_job_configuration_maintenance(job_id: &str, datetime: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\" xmlns:vcn=\"{NS_VCN}\">\
         <ivec:contents><ivec:operation>SetJobConfiguration</ivec:operation>\
         <ivec:param_set servicetype=\"maintenance\"><ivec:jobID>{job_id}</ivec:jobID>\
         <ivec:datetime>{datetime}</ivec:datetime></ivec:param_set></ivec:contents></cmd>"
    )
}

/// EndJob — Canon's template.
pub fn end_job(service: Service, job_id: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" ?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents>\
         <ivec:operation>EndJob</ivec:operation><ivec:param_set servicetype=\"{service}\">\
         <ivec:jobID>{job_id}</ivec:jobID></ivec:param_set></ivec:contents></cmd>"
    )
}

/// TestPrint — Canon's template; `kind` is a TestPrint type from the
/// maintenance capability, e.g. `nozzle_check`.
pub fn test_print(kind: &str, job_id: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents>\
         <ivec:operation>TestPrint</ivec:operation><ivec:param_set servicetype=\"maintenance\">\
         <ivec:type>{kind}</ivec:type><ivec:jobID>{job_id}</ivec:jobID></ivec:param_set></ivec:contents></cmd>"
    )
}

/// Cleaning — Canon's template (`inkgroup` and `type` per the printer's
/// maintenance capability: type regular/deep/choke, inkgroup all/group1/group2).
pub fn cleaning(kind: &str, inkgroup: &str, job_id: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><cmd xmlns:ivec=\"{NS_IVEC}\"><ivec:contents>\
         <ivec:operation>Cleaning</ivec:operation><ivec:param_set servicetype=\"maintenance\">\
         <ivec:inkgroup>{inkgroup}</ivec:inkgroup><ivec:type>{kind}</ivec:type>\
         <ivec:jobID>{job_id}</ivec:jobID></ivec:param_set></ivec:contents></cmd>"
    )
}

/// Text of the first `<tag>` element, e.g. `tag_text(xml, "ivec:response")`.
pub fn tag_text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{tag}>"))?;
    Some(xml[start..start + end].trim())
}

/// Waste ink absorber level (%) from a print GetStatusResponse.
pub fn waste_ink_level(xml: &str) -> Option<u32> {
    let start = xml.find("<ivec:wasteink>")?;
    tag_text(&xml[start..], "ivec:level")?.parse().ok()
}

/// The `<ivec:operation>` of a reply, e.g. `GetStatusResponse`.
pub fn operation_of(xml: &str) -> Option<&str> {
    let start = xml.find("<ivec:operation>")? + "<ivec:operation>".len();
    let end = xml[start..].find("</ivec:operation>")?;
    Some(&xml[start..start + end])
}

/// Split a byte stream holding one or more IVEC documents.
pub fn split_documents(buf: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(buf);
    text.split_inclusive("</cmd>")
        .map(|d| d.trim_matches(['\0', '\r', '\n', ' ']).to_string())
        .filter(|d| !d.is_empty())
        .collect()
}

impl Query {
    /// The operation name the printer answers with.
    pub fn response_operation(self) -> String {
        format!("{}Response", self.operation())
    }
}

/// Put each XML tag on its own line for reading.
pub fn pretty(xml: &str) -> String {
    xml.replace("><", ">\n<")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_matches_canon_template() {
        // Verbatim from libcnbpcnclapicom2.so (cnijfilter2 6.81).
        let canon = r#"<?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>GetCapability</ivec:operation><ivec:param_set servicetype="maintenance"></ivec:param_set></ivec:contents></cmd>"#;
        assert_eq!(query(Query::Capability, Service::Maintenance), canon);
        let canon = r#"<?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>GetStatus</ivec:operation><ivec:param_set servicetype="device"></ivec:param_set></ivec:contents></cmd>"#;
        assert_eq!(query(Query::Status, Service::Device), canon);
    }

    #[test]
    fn job_commands_match_canon_templates() {
        // Canon's EndJob / TestPrint templates from libcnbpcnclapicom2.so,
        // filled with servicetype=maintenance and the maintenance job ID.
        assert_eq!(
            end_job(Service::Maintenance, MAINTENANCE_JOB_ID),
            r#"<?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>EndJob</ivec:operation><ivec:param_set servicetype="maintenance"><ivec:jobID>00000002</ivec:jobID></ivec:param_set></ivec:contents></cmd>"#
        );
        assert_eq!(
            test_print("nozzle_check", MAINTENANCE_JOB_ID),
            r#"<?xml version="1.0" encoding="utf-8"?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>TestPrint</ivec:operation><ivec:param_set servicetype="maintenance"><ivec:type>nozzle_check</ivec:type><ivec:jobID>00000002</ivec:jobID></ivec:param_set></ivec:contents></cmd>"#
        );
    }

    #[test]
    fn full_start_job_matches_canon_template() {
        // Canon's StartJob template with host_environment, filled in.
        assert_eq!(
            start_job_full(Service::Maintenance, MAINTENANCE_JOB_ID, "uuid-x", "mac"),
            r#"<?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/" xmlns:vcn="http://www.canon.com/ns/cmd/2008/07/canon/"><ivec:contents><ivec:operation>StartJob</ivec:operation><ivec:param_set servicetype="maintenance"><ivec:jobID>00000002</ivec:jobID><ivec:bidi>1</ivec:bidi><ivec:jobname/><ivec:username/><ivec:computername/><ivec:job_description><![CDATA[uuid-x]]></ivec:job_description><vcn:host_environment>mac</vcn:host_environment></ivec:param_set></ivec:contents></cmd>"#
        );
        assert!(set_job_configuration_maintenance("00000002", "20261215163000")
            .contains("<ivec:param_set servicetype=\"maintenance\"><ivec:jobID>00000002</ivec:jobID><ivec:datetime>20261215163000</ivec:datetime></ivec:param_set>"));
    }

    #[test]
    fn cleaning_matches_canon_template() {
        // Canon: ...<ivec:inkgroup>all</ivec:inkgroup><ivec:type>regular</ivec:type>%s... with %s = jobID.
        assert_eq!(
            cleaning("regular", "all", MAINTENANCE_JOB_ID),
            r#"<?xml version="1.0" encoding="utf-8"?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>Cleaning</ivec:operation><ivec:param_set servicetype="maintenance"><ivec:inkgroup>all</ivec:inkgroup><ivec:type>regular</ivec:type><ivec:jobID>00000002</ivec:jobID></ivec:param_set></ivec:contents></cmd>"#
        );
    }

    #[test]
    fn reads_waste_ink_level_not_ink_level() {
        let xml = "<ivec:ink><ivec:level>-2</ivec:level></ivec:ink><ivec:wasteink><ivec:item><ivec:level>60</ivec:level></ivec:item></ivec:wasteink>";
        assert_eq!(waste_ink_level(xml), Some(60));
        assert_eq!(waste_ink_level("<ivec:ink><ivec:level>-2</ivec:level></ivec:ink>"), None);
    }

    #[test]
    fn reads_tag_text() {
        let xml = "<ivec:response>OK</ivec:response><ivec:response_detail/>";
        assert_eq!(tag_text(xml, "ivec:response"), Some("OK"));
        assert_eq!(tag_text(xml, "ivec:status"), None);
    }

    #[test]
    fn splits_and_names_documents() {
        let stream = b"<cmd><ivec:operation>GetStatusResponse</ivec:operation></cmd>\r\n<cmd><ivec:operation>GetCapabilityResponse</ivec:operation></cmd>";
        let docs = split_documents(stream);
        assert_eq!(docs.len(), 2);
        assert_eq!(operation_of(&docs[0]), Some("GetStatusResponse"));
        assert_eq!(operation_of(&docs[1]), Some("GetCapabilityResponse"));
        assert_eq!(Query::Capability.response_operation(), "GetCapabilityResponse");
    }
}
