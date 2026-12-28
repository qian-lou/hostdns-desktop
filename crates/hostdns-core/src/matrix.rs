//! RRType response decision matrix and DNS message builders.
//! RRType 响应决策矩阵与 DNS 报文构造。
//!
//! Matrix / 矩阵:
//! - A: returns IPv4 records when configured, otherwise NODATA. / 配置了 IPv4 才返回 A。
//! - AAAA: returns IPv6 records when configured, otherwise NODATA. / 配置了 IPv6 才返回 AAAA。
//! - HTTPS(65) / SVCB(64): always NODATA for a matched rule. / 命中规则时恒返回 NODATA。
//! - Other types (TXT/MX/SRV/...): passthrough to upstream. / 其他类型透传上游。
//! - NODATA carries a synthesized SOA with negative TTL = 1s. / NODATA 附带负缓存 SOA TTL=1s。

use hickory_proto::op::{Edns, Message, MessageType, ResponseCode};
use hickory_proto::rr::rdata::{A, AAAA, SOA};
use hickory_proto::rr::{Name, RData, Record, RecordType};
use std::net::IpAddr;

/// Negative caching TTL for empty/NODATA answers (seconds). / 空记录负缓存 TTL（秒）。
pub const NEGATIVE_TTL_SECONDS: u32 = 1;
/// Authoritative pseudo-zone for synthesized SOA records. / 合成 SOA 使用的伪权威区。
pub const HOSTDNS_ZONE: &str = "hostdns.internal.";
/// Default UDP payload size when the client has no EDNS. / 客户端无 EDNS 时的默认 UDP 载荷。
pub const DEFAULT_UDP_PAYLOAD: usize = 512;
/// Maximum EDNS UDP payload accepted from clients. / 接受的最大 EDNS UDP 载荷。
pub const MAX_UDP_PAYLOAD: usize = 4096;

/// Decision for a matched domain and query type. / 命中域名与查询类型的决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixDecision {
    Answer,
    Nodata,
    Passthrough,
}

/// Apply the PRD RRType decision matrix. / 应用 PRD 的 RRType 决策矩阵。
///
/// Time: O(1) Space: O(1). / 时间复杂度 O(1)，空间复杂度 O(1)。
pub fn decide_for_type(qtype: RecordType, has_v4: bool, has_v6: bool) -> MatrixDecision {
    match qtype {
        RecordType::A => {
            if has_v4 {
                MatrixDecision::Answer
            } else {
                MatrixDecision::Nodata
            }
        }
        RecordType::AAAA => {
            if has_v6 {
                MatrixDecision::Answer
            } else {
                MatrixDecision::Nodata
            }
        }
        RecordType::HTTPS | RecordType::SVCB => MatrixDecision::Nodata,
        _ => MatrixDecision::Passthrough,
    }
}

/// Result of answering a query from a matched rule. / 使用命中规则应答查询的结果。
#[derive(Debug)]
pub enum RuleAnswer {
    Response(Box<Message>),
    Passthrough,
}

/// Build a response skeleton mirroring the request ID, opcode, questions and EDNS.
/// 构造镜像请求 ID、操作码、问题区与 EDNS 的响应骨架。
///
/// Time: O(Q) Space: O(Q) where Q is question count. / 时间复杂度 O(Q)，空间复杂度 O(Q)。
pub fn base_response(req: &Message, rcode: ResponseCode, authoritative: bool) -> Message {
    let mut resp = Message::new();
    resp.set_id(req.id());
    resp.set_message_type(MessageType::Response);
    resp.set_op_code(req.op_code());
    resp.set_authoritative(authoritative);
    resp.set_recursion_desired(req.recursion_desired());
    resp.set_recursion_available(true);
    resp.set_checking_disabled(req.checking_disabled());
    resp.set_response_code(rcode);
    for query in req.queries() {
        resp.add_query(query.clone());
    }
    if let Some(edns) = req.extensions() {
        let mut out = Edns::new();
        out.set_max_payload(edns.max_payload().clamp(512, MAX_UDP_PAYLOAD as u16));
        out.set_version(0);
        out.set_dnssec_ok(edns.dnssec_ok());
        resp.set_edns(out);
    }
    resp
}

/// Synthesized SOA record for negative caching (TTL = 1s by default).
/// 用于负缓存的合成 SOA 记录（默认 TTL=1s）。
///
/// Time: O(1) Space: O(1). / 时间复杂度 O(1)，空间复杂度 O(1)。
pub fn negative_soa_record(ttl: u32) -> Record {
    let mname = Name::from_ascii(HOSTDNS_ZONE).expect("static zone name");
    let rname = Name::from_ascii("hostmaster.hostdns.internal.").expect("static rname");
    let soa = SOA::new(mname.clone(), rname, 1, 3600, 600, 86400, ttl);
    Record::from_rdata(mname, ttl, RData::SOA(soa))
}

/// Build NOERROR + empty answer with a short-lived SOA in authority.
/// 构造 NOERROR 空记录响应，并在权威区附带短 TTL 的 SOA。
///
/// Time: O(Q) Space: O(Q). / 时间复杂度 O(Q)，空间复杂度 O(Q)。
pub fn build_nodata(req: &Message) -> Message {
    let mut resp = base_response(req, ResponseCode::NoError, true);
    resp.add_name_server(negative_soa_record(NEGATIVE_TTL_SECONDS));
    resp
}

/// Build a local rule answer per the RRType matrix. / 按 RRType 矩阵构造本地规则应答。
///
/// Time: O(R) where R is the matched IP count. Space: O(R). / 时间复杂度 O(R)，空间复杂度 O(R)。
pub fn answer_from_rule(req: &Message, ips: &[IpAddr], ttl: u32) -> RuleAnswer {
    let Some(query) = req.queries().first() else {
        return RuleAnswer::Response(Box::new(base_response(
            req,
            ResponseCode::FormErr,
            false,
        )));
    };
    answer_from_rule_with_name(req, query.name(), ips, ttl)
}

/// Same as [`answer_from_rule`], but emits answer records under `owner` (used
/// for CNAME chain targets whose owner differs from the question name).
/// 与 `answer_from_rule` 相同，但应答记录使用指定的 `owner` 名称（用于 CNAME 链目标）。
pub fn answer_from_rule_with_name(
    req: &Message,
    owner: &Name,
    ips: &[IpAddr],
    ttl: u32,
) -> RuleAnswer {
    let Some(query) = req.queries().first() else {
        return RuleAnswer::Response(Box::new(base_response(
            req,
            ResponseCode::FormErr,
            false,
        )));
    };
    let qname = owner.clone();
    let qtype = query.query_type();
    let has_v4 = ips.iter().any(IpAddr::is_ipv4);
    let has_v6 = ips.iter().any(IpAddr::is_ipv6);
    match decide_for_type(qtype, has_v4, has_v6) {
        MatrixDecision::Passthrough => RuleAnswer::Passthrough,
        MatrixDecision::Nodata => RuleAnswer::Response(Box::new(build_nodata(req))),
        MatrixDecision::Answer => {
            let mut resp = base_response(req, ResponseCode::NoError, true);
            let mut count = 0usize;
            for ip in ips {
                match (qtype, ip) {
                    (RecordType::A, IpAddr::V4(v4)) => {
                        resp.add_answer(Record::from_rdata(qname.clone(), ttl, RData::A(A(*v4))));
                        count += 1;
                    }
                    (RecordType::AAAA, IpAddr::V6(v6)) => {
                        resp.add_answer(Record::from_rdata(qname.clone(), ttl, RData::AAAA(AAAA(*v6))));
                        count += 1;
                    }
                    _ => {}
                }
            }
            if count == 0 {
                RuleAnswer::Response(Box::new(build_nodata(req)))
            } else {
                RuleAnswer::Response(Box::new(resp))
            }
        }
    }
}

pub fn build_error(req: &Message, rcode: ResponseCode) -> Message {
    base_response(req, rcode, false)
}

/// Encode a response, truncating answers if it exceeds the UDP payload limit.
/// 编码响应；超过 UDP 载荷上限时置 TC 截断标志并清空负载。
///
/// Time: O(B) where B is encoded size. Space: O(B). / 时间复杂度 O(B)，空间复杂度 O(B)。
pub fn encode_for_transport(
    req: &Message,
    resp: &Message,
    is_tcp: bool,
) -> Result<Vec<u8>, hickory_proto::error::ProtoError> {
    let bytes = resp.to_vec()?;
    if is_tcp {
        return Ok(bytes);
    }
    let max_payload = req
        .extensions()
        .as_ref()
        .map(|edns| usize::from(edns.max_payload()).clamp(DEFAULT_UDP_PAYLOAD, MAX_UDP_PAYLOAD))
        .unwrap_or(DEFAULT_UDP_PAYLOAD);
    if bytes.len() <= max_payload {
        return Ok(bytes);
    }
    let mut truncated = resp.clone();
    truncated.take_answers();
    truncated.take_name_servers();
    truncated.take_additionals();
    truncated.set_truncated(true);
    truncated.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hickory_proto::op::Query;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn request(domain: &str, qtype: RecordType) -> Message {
        let mut req = Message::new();
        req.set_id(0x1234);
        req.add_query(Query::query(
            Name::from_ascii(format!("{domain}.")).unwrap(),
            qtype,
        ));
        req
    }

    fn answer_ips(resp: &Message) -> Vec<IpAddr> {
        resp.answers()
            .iter()
            .filter_map(|record| match record.data() {
                Some(RData::A(a)) => Some(IpAddr::V4(a.0)),
                Some(RData::AAAA(aaaa)) => Some(IpAddr::V6(aaaa.0)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn matrix_decisions_cover_all_cases() {
        // Only IPv4
        assert_eq!(decide_for_type(RecordType::A, true, false), MatrixDecision::Answer);
        assert_eq!(decide_for_type(RecordType::AAAA, true, false), MatrixDecision::Nodata);
        assert_eq!(decide_for_type(RecordType::HTTPS, true, false), MatrixDecision::Nodata);
        assert_eq!(decide_for_type(RecordType::SVCB, true, false), MatrixDecision::Nodata);
        assert_eq!(decide_for_type(RecordType::TXT, true, false), MatrixDecision::Passthrough);
        assert_eq!(decide_for_type(RecordType::MX, true, false), MatrixDecision::Passthrough);
        assert_eq!(decide_for_type(RecordType::SRV, true, false), MatrixDecision::Passthrough);
        // Only IPv6
        assert_eq!(decide_for_type(RecordType::A, false, true), MatrixDecision::Nodata);
        assert_eq!(decide_for_type(RecordType::AAAA, false, true), MatrixDecision::Answer);
        // Both
        assert_eq!(decide_for_type(RecordType::A, true, true), MatrixDecision::Answer);
        assert_eq!(decide_for_type(RecordType::AAAA, true, true), MatrixDecision::Answer);
        assert_eq!(decide_for_type(RecordType::HTTPS, true, true), MatrixDecision::Nodata);
    }

    #[test]
    fn a_answer_has_ttl_one_and_mirrors_id() {
        let req = request("api.dev.com", RecordType::A);
        let RuleAnswer::Response(resp) =
            answer_from_rule(&req, &[ip("192.168.1.10")], 1)
        else {
            panic!("expected response");
        };
        assert_eq!(resp.id(), 0x1234);
        assert_eq!(resp.response_code(), ResponseCode::NoError);
        let answers = resp.answers();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].ttl(), 1);
        assert_eq!(answer_ips(&resp), vec![ip("192.168.1.10")]);
    }

    #[test]
    fn configurable_ttl_is_applied() {
        let req = request("api.dev.com", RecordType::A);
        let RuleAnswer::Response(resp) =
            answer_from_rule(&req, &[ip("10.0.0.1")], 30)
        else {
            panic!("expected response");
        };
        assert_eq!(resp.answers()[0].ttl(), 30);
    }

    #[test]
    fn aaaa_on_v4_only_is_nodata_with_negative_ttl_one() {
        let req = request("api.dev.com", RecordType::AAAA);
        let RuleAnswer::Response(resp) =
            answer_from_rule(&req, &[ip("10.0.0.1")], 30)
        else {
            panic!("expected response");
        };
        assert_eq!(resp.response_code(), ResponseCode::NoError);
        assert!(resp.answers().is_empty());
        let soa = resp.name_servers().first().expect("soa present");
        assert_eq!(soa.ttl(), NEGATIVE_TTL_SECONDS);
        match soa.data() {
            Some(RData::SOA(soa_data)) => assert_eq!(soa_data.minimum(), NEGATIVE_TTL_SECONDS),
            other => panic!("expected SOA, got {other:?}"),
        }
    }

    #[test]
    fn https_and_svcb_are_intercepted_with_nodata() {
        for qtype in [RecordType::HTTPS, RecordType::SVCB] {
            let req = request("api.dev.com", qtype);
            let RuleAnswer::Response(resp) =
                answer_from_rule(&req, &[ip("10.0.0.1"), ip("::1")], 1)
            else {
                panic!("expected response");
            };
            assert_eq!(resp.response_code(), ResponseCode::NoError);
            assert!(resp.answers().is_empty());
            assert_eq!(resp.name_servers().len(), 1);
        }
    }

    #[test]
    fn v6_only_answers_aaaa_and_nodata_for_a() {
        let req6 = request("v6.dev.com", RecordType::AAAA);
        let RuleAnswer::Response(resp6) =
            answer_from_rule(&req6, &[ip("fd00::10")], 1)
        else {
            panic!("expected response");
        };
        assert_eq!(answer_ips(&resp6), vec![ip("fd00::10")]);
        let req4 = request("v6.dev.com", RecordType::A);
        let RuleAnswer::Response(resp4) =
            answer_from_rule(&req4, &[ip("fd00::10")], 1)
        else {
            panic!("expected response");
        };
        assert!(resp4.answers().is_empty());
        assert_eq!(resp4.name_servers().len(), 1);
    }

    #[test]
    fn dual_stack_returns_matching_family() {
        let ips = [ip("10.0.0.1"), ip("fd00::1")];
        let req4 = request("dual.dev.com", RecordType::A);
        let RuleAnswer::Response(resp4) = answer_from_rule(&req4, &ips, 1) else {
            panic!("expected response");
        };
        assert_eq!(answer_ips(&resp4), vec![ip("10.0.0.1")]);
        let req6 = request("dual.dev.com", RecordType::AAAA);
        let RuleAnswer::Response(resp6) = answer_from_rule(&req6, &ips, 1) else {
            panic!("expected response");
        };
        assert_eq!(answer_ips(&resp6), vec![ip("fd00::1")]);
    }

    #[test]
    fn txt_passes_through() {
        let req = request("api.dev.com", RecordType::TXT);
        assert!(matches!(
            answer_from_rule(&req, &[ip("10.0.0.1")], 1),
            RuleAnswer::Passthrough
        ));
    }

    #[test]
    fn udp_truncates_when_over_payload() {
        let req = request("many.dev.com", RecordType::A);
        let mut ips = Vec::new();
        for i in 0..100u8 {
            ips.push(IpAddr::from([10, 0, 0, i]));
        }
        let RuleAnswer::Response(resp) = answer_from_rule(&req, &ips, 1) else {
            panic!("expected response");
        };
        let udp = encode_for_transport(&req, &resp, false).unwrap();
        assert!(udp.len() <= DEFAULT_UDP_PAYLOAD);
        let decoded = Message::from_vec(&udp).unwrap();
        assert!(decoded.truncated());
        assert!(decoded.answers().is_empty());
        let tcp = encode_for_transport(&req, &resp, true).unwrap();
        assert!(tcp.len() > DEFAULT_UDP_PAYLOAD);
        let decoded_tcp = Message::from_vec(&tcp).unwrap();
        assert!(!decoded_tcp.truncated());
        assert_eq!(decoded_tcp.answers().len(), 100);
    }
}
