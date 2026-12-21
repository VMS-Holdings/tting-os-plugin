use crate::assist::engine::*;
use crate::assist::model::*;
use crate::assist::store::Store;
use crate::text::Texts;
use chrono::NaiveDate;
use serde_json::json;
use std::path::Path;

fn texts() -> Texts {
    Texts::load(Path::new(env!("CARGO_MANIFEST_DIR")), "assist")
}

fn d(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

fn tmp_store(name: &str) -> Store {
    let dir = std::env::temp_dir().join(format!(
        "customer_service_assist_test_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    Store::new(&dir.join("customer_service.sqlite"))
}

#[test]
fn windows_end_on_the_given_day() {
    let w = windows("day", d("2026-12-21"));
    assert_eq!(
        (w.cur_from, w.cur_to, w.prev_from, w.prev_to),
        (
            d("2026-12-15"),
            d("2026-12-21"),
            d("2026-12-08"),
            d("2026-12-14")
        )
    );
    assert_eq!(w.grain, "day");
    let w = windows("hour", d("2026-12-21"));
    assert_eq!(w.grain, "day");
    let w = windows("week", d("2026-12-21"));
    assert_eq!(
        (w.grain, w.cur_from, w.prev_to),
        ("week", d("2026-11-24"), d("2026-11-23"))
    );
}

#[test]
fn group_totals_add_counts_and_average_rates() {
    let series = json!([
        { "t": "2026-12-15", "value": 10.0, "by": "전화" },
        { "t": "2026-12-16", "value": 20.0, "by": "전화" },
        { "t": "2026-12-15", "value": 5.0, "by": "채널톡" },
        { "t": "2026-12-15", "value": 1.0 }
    ]);
    assert_eq!(
        group_totals(&series, true),
        vec![("전화".to_string(), 30.0), ("채널톡".to_string(), 5.0)]
    );
    assert_eq!(
        group_totals(&series, false),
        vec![("전화".to_string(), 15.0), ("채널톡".to_string(), 5.0)]
    );
}

#[test]
fn movers_sort_by_size_of_change() {
    let cur = vec![
        ("a".to_string(), 10.0),
        ("b".to_string(), 50.0),
        ("c".to_string(), 7.0),
    ];
    let prev = vec![
        ("a".to_string(), 12.0),
        ("b".to_string(), 20.0),
        ("c".to_string(), 7.0),
        ("gone".to_string(), 9.0),
    ];
    let m = movers(&cur, &prev, 3);
    assert_eq!(
        m.iter().map(|x| x.group.as_str()).collect::<Vec<_>>(),
        vec!["b", "a"]
    );
    assert_eq!(m[0].delta, 30.0);
}

#[test]
fn metric_evidence_formats_values_and_changes() {
    let t = texts();
    let w = W {
        texts: &t,
        lang: "ko",
    };
    let facts = MetricFacts {
        name: "환불률".into(),
        unit: "%".into(),
        target: Some(3.0),
        cur: Some(3.4),
        prev: Some(2.5),
        breakdowns: vec![(
            "VOC 분류".into(),
            "%".into(),
            vec![Mover {
                group: "상품 불량".into(),
                cur: Some(1.2),
                prev: Some(0.68),
                delta: 0.52,
            }],
        )],
    };
    let ev = metric_evidence(&facts, &w, 1);
    let pairs: Vec<(String, String, String)> = ev
        .iter()
        .map(|e| {
            (
                e.id.clone(),
                e.ev.label.clone(),
                e.ev.value.clone().unwrap(),
            )
        })
        .collect();
    assert_eq!(pairs[0], ("m1".into(), "환불률".into(), "3.4%".into()));
    assert_eq!(pairs[1].2, "3%");
    assert_eq!(pairs[3].2, "+0.9%p");
    assert_eq!(pairs[4].1, "VOC 분류 상품 불량");
    assert_eq!(pairs[4].2, "1.2% (+0.52%p)");

    let money = MetricFacts {
        name: "매출".into(),
        unit: "원".into(),
        cur: Some(1_285_000_000.0),
        prev: Some(1_000_000_000.0),
        ..Default::default()
    };
    let ev = metric_evidence(&money, &w, 7);
    assert_eq!(ev[0].id, "m7");
    assert_eq!(ev[0].ev.value.as_deref(), Some("12.85억원"));
    assert_eq!(ev[2].ev.value.as_deref(), Some("+28.5%"));
}

#[test]
fn numbers_are_read_without_separators() {
    assert_eq!(
        numbers("주문 1,240.50원, 3.40% 그리고 12.85억"),
        vec!["1240.5", "3.4", "12.85"]
    );
    assert_eq!(numbers("0.52%p"), vec!["0.52"]);
    let allowed = allowed_numbers(["환불률 3.4%", "+0.9%p"]);
    assert!(unsupported("환불률 3.4%에서 0.9%p 올랐어요", &allowed).is_empty());
    assert_eq!(unsupported("2주 안에 41% 줄어요", &allowed), vec!["41"]);
}

fn pool() -> Vec<Ev> {
    vec![
        Ev {
            id: "m1".into(),
            ev: Evidence {
                kind: "metric".into(),
                label: "환불률".into(),
                value: Some("3.4%".into()),
                ..Default::default()
            },
            text: String::new(),
        },
        doc_ev(
            "d1".into(),
            "CS/정책/반품정책.md".into(),
            "CS/정책/반품정책.md".into(),
            "불량 교환은 왕복 배송비를 회사가 낸다. 30일 안 접수.".into(),
            false,
        ),
    ]
}

#[test]
fn options_without_evidence_or_with_made_up_numbers_are_dropped() {
    let v = json!({ "options": [
        { "title": "지퍼 검수 추가", "why": "환불률이 3.4%예요.", "evidence": ["m1", "d1", "m1", "x9"], "steps": ["검수 요청", "  "], "effect": "환불률 -0.3%p 예상", "risk": "출고 지연" },
        { "title": "근거 없는 안", "why": "좋아 보여요.", "evidence": [], "steps": [], "effect": "", "risk": "" },
        { "title": "숫자 지어낸 안", "why": "문의가 512건 늘었어요.", "evidence": ["m1"], "steps": ["a"], "effect": "", "risk": "" },
        { "title": "교환 쿠폰 먼저", "why": "30일 안 접수면 교환돼요.", "evidence": [{ "id": "d1" }], "steps": ["쿠폰 기준 정하기"], "effect": "환불 감소", "risk": "비용" }
    ] });
    let (opts, dropped) = options_from(&v, &pool(), &[]);
    assert_eq!(dropped, 2);
    assert_eq!(opts.len(), 2);
    assert_eq!(opts[0].n, 1);
    assert_eq!(opts[0].evidence.len(), 2);
    assert_eq!(opts[0].steps.len(), 1);
    assert_eq!(opts[1].n, 2);
    assert_eq!(
        opts[1].evidence[0].path.as_deref(),
        Some("CS/정책/반품정책.md")
    );
}

#[test]
fn ideas_keep_cited_ones() {
    let v = json!({ "ideas": [{ "idea": "불량 교환 고객에게 쿠폰", "evidence": ["d1"] }, { "idea": "무작정 할인", "evidence": [] }] });
    let (ideas, dropped) = ideas_from(&v, &pool(), &[]);
    assert_eq!((ideas.len(), dropped), (1, 1));
}

#[test]
fn task_text_has_checked_steps_and_evidence() {
    let t = texts();
    let w = W {
        texts: &t,
        lang: "ko",
    };
    let o = Opt {
        n: 1,
        title: "지퍼 검수 추가".into(),
        why: "불량이 많아요.".into(),
        evidence: pool().into_iter().map(|e| e.ev).collect(),
        steps: vec![
            Step {
                text: "검수 요청".into(),
                on: true,
            },
            Step {
                text: "빼는 단계".into(),
                on: false,
            },
        ],
        effect: "환불 감소".into(),
        risk: "출고 지연".into(),
        ..Default::default()
    };
    let text = option_task_text(&o, &w);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "지퍼 검수 추가");
    assert!(text.contains("- 검수 요청"));
    assert!(!text.contains("빼는 단계"));
    assert!(text.contains("환불률 3.4%, CS/정책/반품정책.md"));
}

#[test]
fn suggestions_keep_listed_choices() {
    let choices = vec![
        "전액 환불".to_string(),
        "부분 환불".to_string(),
        "반려".to_string(),
    ];
    let keys = vec!["Q-1".to_string(), "Q-2".to_string()];
    let v = json!({ "items": [
        { "key": "Q-1", "choice": "전액 환불", "why": "불량 사진 있음", "confidence": 91, "alts": [{ "choice": "반려", "confidence": 5 }, { "choice": "전액 환불", "confidence": 3 }, { "choice": "없는 것", "confidence": 50 }] },
        { "key": "Q-2", "choice": "쿠폰", "why": "", "confidence": 0.7, "alts": [] },
        { "key": "Q-9", "choice": "반려", "why": "", "confidence": 50, "alts": [] }
    ] });
    let s = suggestions_from(&v, &choices, &keys);
    assert_eq!(s.len(), 1);
    let q1 = &s["Q-1"];
    assert_eq!((q1.choice.as_str(), q1.confidence), ("전액 환불", 91.0));
    assert_eq!(q1.alts.len(), 1);
    assert_eq!(q1.alts[0].choice, "반려");
    let v = json!({ "items": [{ "key": "Q-2", "choice": " 반려 ", "why": "", "confidence": 0.7, "alts": [] }] });
    assert_eq!(
        suggestions_from(&v, &choices, &keys)["Q-2"].confidence,
        70.0
    );
}

#[test]
fn accuracy_counts_matches() {
    let j = |sug: &str, chosen: &str| Judgment {
        suggested: Some(Suggest {
            choice: sug.into(),
            ..Default::default()
        }),
        chosen: Some(chosen.into()),
        ..Default::default()
    };
    let list = vec![j("a", "a"), j("a", "b"), j("b", "b"), j("c", "c")];
    assert_eq!(accuracy(&list), Some((75, 4)));
    assert_eq!(accuracy(&[]), None);
    assert_eq!(judged_status(&list[0], "a"), "picked");
    assert_eq!(judged_status(&list[0], "b"), "fixed");
}

#[test]
fn judge_input_uses_past_choices_as_examples() {
    let dcs = Decision {
        name: "처리 방식".into(),
        choices: vec!["a".into(), "b".into()],
        guide: "VIP 우선".into(),
        ..Default::default()
    };
    let ex = vec![Judgment {
        row: json!({ "제목": "x", "긴": "가".repeat(400), "빈": null }),
        chosen: Some("b".into()),
        ..Default::default()
    }];
    let v = judge_input(&dcs, &ex, &[("Q-1".into(), json!({ "제목": "y" }))], "ko");
    assert_eq!(v["examples"][0]["choice"], "b");
    assert!(v["examples"][0]["record"]["빈"].is_null());
    assert_eq!(
        v["examples"][0]["record"]["긴"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        301
    );
    assert_eq!(v["records"][0]["key"], "Q-1");
}

#[test]
fn store_keeps_recs_decisions_and_judgments() {
    let st = tmp_store("store");
    let mut r = Rec {
        id: "r1".into(),
        kind: "recommend".into(),
        at: "2026-12-21T01:00:00Z".into(),
        status: "done".into(),
        ..Default::default()
    };
    r.source.alert = Some(AlertRef {
        id: "al1".into(),
        ..Default::default()
    });
    r.source.metric = "m".into();
    st.put_rec(&r).unwrap();
    let mut r2 = r.clone();
    r2.id = "r2".into();
    r2.at = "2026-12-21T02:00:00Z".into();
    st.put_rec(&r2).unwrap();
    assert_eq!(st.latest("recommend", "al1", "").unwrap().id, "r2");
    assert!(st.latest("ideas", "al1", "").is_none());
    let mut q = r.clone();
    q.id = "q1".into();
    q.status = "queued".into();
    q.source.alert = None;
    st.put_rec(&q).unwrap();
    assert_eq!(st.latest("recommend", "", "m").unwrap().id, "q1");
    assert_eq!(st.recs_with_status("queued").len(), 1);
    assert_eq!(st.recs(None, 10).len(), 3);

    let dcs = Decision {
        id: "d1".into(),
        name: "x".into(),
        ..Default::default()
    };
    st.put_decision(&dcs).unwrap();
    let mut j = Judgment {
        decision: "d1".into(),
        key: "Q-1".into(),
        at: "2026-12-21 10:00:00".into(),
        status: "pending".into(),
        ..Default::default()
    };
    st.put_judgment(&j).unwrap();
    assert_eq!(st.count("d1", true), 1);
    j.status = "picked".into();
    j.chosen = Some("a".into());
    j.decided_at = Some("2026-12-21T03:00:00Z".into());
    st.put_judgment(&j).unwrap();
    assert_eq!((st.count("d1", true), st.count("d1", false)), (0, 1));
    assert!(st.known_keys("d1").contains("Q-1"));
    st.delete_decision("d1").unwrap();
    assert_eq!(st.count("d1", false), 0);
}

#[test]
fn mcp_returns_saved_or_queues_once() {
    let st = tmp_store("mcp");
    let args = json!({ "alert_id": "al9" });
    let first = crate::assist::mcp::call(&st, "customer_service_recommend", &args);
    let rec: serde_json::Value =
        serde_json::from_str(first["content"][1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(rec["status"], "queued");
    let again = crate::assist::mcp::call(&st, "customer_service_recommend", &args);
    let rec2: serde_json::Value =
        serde_json::from_str(again["content"][1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(rec2["id"], rec["id"]);
    assert_eq!(st.recs_with_status("queued").len(), 1);
    assert_eq!(
        crate::assist::mcp::call(&st, "customer_service_recommend", &json!({}))["isError"],
        true
    );
}

#[test]
fn a_task_is_captured_with_title_and_body() {
    assert_eq!(
        crate::util::capture_args("환불 급증\n환불 문의 21건\n근거: 표"),
        json!({ "title": "환불 급증", "body": "환불 문의 21건\n근거: 표" })
    );
    assert_eq!(
        crate::util::capture_args("환불 급증"),
        json!({ "title": "환불 급증" })
    );
}

#[test]
fn evidence_ids_do_not_show_in_sentences() {
    let pool = vec![
        doc_ev("m1".into(), "a".into(), String::new(), "a".into(), false),
        doc_ev("m5".into(), "b".into(), String::new(), "b".into(), false),
    ];
    assert_eq!(
        without_ids("채널톡(m5)과 전화 (m1, m5)는 늘었다", &pool),
        "채널톡과 전화는 늘었다"
    );
    assert_eq!(
        without_ids("지표 값(m1, 40.65분)과 목표(30분), 기타 [m9]", &pool),
        "지표 값(40.65분)과 목표(30분), 기타 [m9]"
    );
    assert_eq!(without_ids("닫지 않은 (m5", &pool), "닫지 않은 (m5");
}
