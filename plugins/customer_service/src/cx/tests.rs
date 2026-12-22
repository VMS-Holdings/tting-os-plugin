//! CX section: metric definitions and staffing numbers, one value on every screen, help desk paging with rate
//! limits and resume points (fixed JSON instead of real accounts), quality score edits and masked exports.
use crate::cx::app::{App, Model};
use crate::cx::connect::{self, Creds, Http, Resp, Source, Step};
use crate::cx::metrics::{self, Scope, band, derive, staffing};
use crate::cx::model::*;
use crate::cx::util::now_local;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

fn dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("cx-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ticket(
    id: &str,
    created: &str,
    first: Option<&str>,
    closed: Option<&str>,
    channel: &str,
    agent: &str,
) -> Ticket {
    Ticket {
        source: "csv".into(),
        ext_id: id.into(),
        channel: channel.into(),
        first_speaker: "customer".into(),
        created_at: created.into(),
        updated_at: created.into(),
        first_response_at: first.map(String::from),
        closed_at: closed.map(String::from),
        last_message_at: closed.or(first).map(String::from),
        end_agent: if agent.is_empty() {
            String::new()
        } else {
            format!("csv:{agent}")
        },
        start_agent: if agent.is_empty() {
            String::new()
        } else {
            format!("csv:{agent}")
        },
        customer_key: format!("c-{id}"),
        body: format!("customer: 문의 {id}\nagent: 답변"),
        ..Default::default()
    }
}

#[test]
fn derived_values_follow_the_definitions() {
    let s = Settings::default();
    let now = crate::cx::util::parse("2026-12-21T12:00:00").unwrap();
    let t = ticket(
        "1",
        "2026-12-21T09:00:00",
        Some("2026-12-21T09:04:00"),
        Some("2026-12-21T09:34:00"),
        "chat",
        "kim",
    );
    let d = derive(&t, &s, now);
    assert!(d.inbound && d.answered);
    assert_eq!(d.frt_min, Some(4.0));
    assert_eq!(d.handle_min, Some(30.0));
    assert_eq!(d.resolve_min, Some(34.0));
    assert_eq!(d.sla_met, Some(true)); // chat target 5 minutes
    assert!((d.cost.unwrap() - 2_500_000.0 * 30.0 / 9_900.0).abs() < 1e-6);

    // No close event: closed at the last message once an hour has passed since it.
    let mut open = ticket(
        "2",
        "2026-12-21T10:00:00",
        Some("2026-12-21T10:10:00"),
        None,
        "chat",
        "kim",
    );
    open.last_message_at = Some("2026-12-21T10:40:00".into());
    let d = derive(&open, &s, now);
    assert_eq!(d.close_eff.as_deref(), Some("2026-12-21T10:40:00"));
    assert_eq!(d.handle_min, Some(30.0));
    assert_eq!(d.sla_met, Some(false));
    let early = crate::cx::util::parse("2026-12-21T11:00:00").unwrap();
    assert_eq!(derive(&open, &s, early).close_eff, None);

    // Phone: the measured call minutes are the handling time; an unanswered call misses the target.
    let mut call = ticket(
        "3",
        "2026-12-21T09:00:00",
        None,
        Some("2026-12-21T09:02:00"),
        "phone",
        "lee",
    );
    call.work_min = Some(6.5);
    let d = derive(&call, &s, now);
    assert_eq!(d.handle_min, Some(6.5));
    assert!(!d.answered);
    assert_eq!(d.sla_met, Some(false));
}

#[test]
fn occupancy_and_needed_agents_match_the_staffing_guide() {
    let mut s = Settings::default();
    s.hours_per_day = 8.0;
    s.days_per_week = 5.0;
    s.shrinkage_pct = 0.0;
    // One week: 8 h x 5 days = 2,400 minutes per agent.
    let st = staffing(2_400.0, 2, 7, &s);
    assert_eq!(st.per_agent_min, 2_400.0);
    assert_eq!(st.available_min, 4_800.0);
    assert_eq!(st.occupancy, Some(50.0));
    assert_eq!(st.band, "room");
    assert_eq!(st.needed, Some(2)); // ceil(2400 / (2400 x 0.85)) = ceil(1.18)
    // 276 conversations x 17 minutes in a day with 5 agents on 13 hours: about 148%, overtime.
    let mut day = Settings::default();
    day.hours_per_day = 13.0;
    day.days_per_week = 7.0;
    day.shrinkage_pct = 0.0;
    let st = staffing(276.0 * 17.0, 5, 1, &day);
    assert!(
        (st.occupancy.unwrap() - 120.3).abs() < 0.1,
        "{:?}",
        st.occupancy
    );
    assert_eq!(st.band, "over");
    assert_eq!(st.needed, Some(8)); // 4,692 / (780 x 0.85) = 7.08
    assert_eq!(st.gap, Some(3));
    // Shrinkage takes time away from every agent.
    s.shrinkage_pct = 20.0;
    assert_eq!(staffing(1_920.0, 1, 7, &s).occupancy, Some(100.0));
    for (pct, key) in [
        (120.0, "over"),
        (97.0, "hire"),
        (92.0, "stress"),
        (86.0, "fatigue"),
        (82.0, "best"),
        (75.0, "training"),
        (65.0, "some_room"),
        (55.0, "room"),
        (45.0, "consider_cut"),
        (20.0, "cut"),
    ] {
        assert_eq!(band(pct).0, key, "{pct}");
    }
    // Chats count by concurrency: 300 chat minutes at 3 at once are 100 minutes of work.
    let by = vec![
        (
            "chat".to_string(),
            metrics::Kpis {
                handle_total: 300.0,
                ..Default::default()
            },
        ),
        (
            "phone".to_string(),
            metrics::Kpis {
                handle_total: 50.0,
                ..Default::default()
            },
        ),
    ];
    assert_eq!(metrics::load_minutes(&by, &Settings::default()), 150.0);
}

// ---------- end to end ----------

/// Answers classification and quality prompts from the conversation text.
struct FakeModel;

impl Model for FakeModel {
    fn json(&self, system: &str, input: &Value, _: &Value) -> Result<Value, String> {
        if system.contains("propose the categories") {
            return Ok(
                json!({ "q_type": ["배송 지연", "환불 요청"], "service_type": ["배송"], "customer_type": ["재구매"] }),
            );
        }
        if system.contains("You draft a reply") {
            // Always claims the first passage answers: the plugin must check that it holds the question.
            // Uses the passage that shares the question's first word, else the first one.
            let q = input["question"].as_str().unwrap_or_default();
            let word = q.split_whitespace().next().unwrap_or_default();
            let list = input["passages"].as_array().cloned().unwrap_or_default();
            let i = list
                .iter()
                .position(|p| p["text"].as_str().unwrap_or_default().contains(word))
                .unwrap_or(0);
            let text = list
                .get(i)
                .and_then(|p| p["text"].as_str())
                .unwrap_or_default();
            return Ok(
                json!({ "found": true, "reply": format!("안내드려요. {text}"), "used": i + 1 }),
            );
        }
        if system.contains("You label") {
            let items: Vec<Value> = input["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|it| {
                    let text = it["text"].as_str().unwrap_or_default();
                    let refund = text.contains("환불");
                    json!({ "id": it["id"], "q_type": if refund { "환불 요청" } else { "배송 지연" }, "service_type": "배송",
                        "customer_type": "없는 값", "angry": text.contains("소비자원"), "sent_in": "negative", "sent_out": "neutral",
                        "summary": { "ask": format!("요약 {}", it["id"].as_str().unwrap()), "done": "안내", "note": "" },
                        "keywords": if refund { json!(["환불 지연"]) } else { json!(["배송 지연", "송장"]) } })
                })
                .collect();
            return Ok(json!({ "items": items }));
        }
        // Quality check: full marks except empathy, one forbidden phrase on line 2.
        Ok(json!({ "items": [
            { "id": "greet", "score": 10, "reason": "", "lines": [2] },
            { "id": "care", "score": 15, "reason": "사과가 없음", "lines": [2, 99] }
        ], "forbidden": [{ "line": 2, "phrase": "규정상 안 됩니다" }] }))
    }
}

fn call(app: &Arc<App>, method: &str, args: Value) -> Value {
    app.handle("call", &json!({ "method": method, "args": args }))
        .unwrap_or_else(|e| panic!("{method}: {e:?}"))
}

fn call_err(app: &Arc<App>, method: &str, args: Value) -> String {
    app.handle("call", &json!({ "method": method, "args": args }))
        .err()
        .map(|e| e.1)
        .unwrap_or_default()
}

fn setup(name: &str) -> (Arc<App>, Arc<crate::data::app::App>, std::path::PathBuf) {
    let d = dir(name);
    let host = json!({ "host": { "dir": env!("CARGO_MANIFEST_DIR"), "data_dir": d, "db_path": d.join("customer_service.sqlite"), "lang": "ko", "config": { "model": "auto" } } });
    let data = Arc::new(crate::data::app::App::new(crate::link::Link::alone("data")));
    data.handle("activate", &host).unwrap();
    let app = Arc::new(App::with_fakes(
        crate::link::Link::alone("cx"),
        Some(Arc::new(FakeModel)),
        None,
        HashMap::new(),
    ));
    app.handle("activate", &host).unwrap();
    (app, data, d)
}

const PHONE: &str = "통화ID,통화시작,구분,부재,통화시간(초),상담원,고객명,전화번호,녹취텍스트,만족도
P1,2026-12-14 09:00,수신,,300,김하늘,홍길동,010-1234-5678,고객: 배송이 늦어요|상담원: 규정상 안 됩니다,5
P2,2026-12-14 10:00,수신,부재,0,,김철수,010-2222-3333,,
P3,2026-12-15 11:00,발신,,120,이준호,박영희,010-4444-5555,상담원: 환불 안내드립니다,4
P4,2026-12-16 14:00,수신,,600,이준호,박영희,010-4444-5555,고객: 환불 언제 돼요 소비자원에 신고할게요|상담원: 확인하겠습니다,2
";

#[test]
fn every_screen_shows_the_same_numbers() {
    let (app, data, _d) = setup("same");
    let peek = call(
        &app,
        "import_csv",
        json!({ "text": PHONE, "source": "phone", "peek": true }),
    );
    assert_eq!(peek["map"]["created_at"], "통화시작");
    assert_eq!(peek["map"]["talk_seconds"], "통화시간(초)");
    let r = call(
        &app,
        "import_csv",
        json!({ "text": PHONE, "source": "phone" }),
    );
    assert_eq!(r["new"], 4);
    // Importing the same file again changes nothing.
    assert_eq!(
        call(
            &app,
            "import_csv",
            json!({ "text": PHONE, "source": "phone" })
        )["new"],
        0
    );
    // Chats on the same days.
    let store = app.store();
    let chats = vec![
        (
            ticket(
                "C1",
                "2026-12-14T09:00:00",
                Some("2026-12-14T09:03:00"),
                Some("2026-12-14T09:33:00"),
                "chat",
                "김하늘",
            ),
            vec![],
        ),
        (
            ticket(
                "C2",
                "2026-12-15T09:00:00",
                Some("2026-12-15T09:10:00"),
                Some("2026-12-15T10:10:00"),
                "kakao",
                "이준호",
            ),
            vec![],
        ),
    ];
    store
        .upsert_accounts(&[
            Account {
                id: "csv:김하늘".into(),
                source: "csv".into(),
                ext_id: "김하늘".into(),
                name: "김하늘".into(),
                kind: "agent".into(),
                ..Default::default()
            },
            Account {
                id: "csv:이준호".into(),
                source: "csv".into(),
                ext_id: "이준호".into(),
                name: "이준호".into(),
                kind: "agent".into(),
                ..Default::default()
            },
        ])
        .unwrap();
    store.upsert(&chats, now_local()).unwrap();
    let people = call(&app, "people", json!({}));
    // Phone and chat accounts of the same name are one person.
    assert_eq!(people["people"].as_array().unwrap().len(), 2);

    let suggested = call(&app, "suggest_types", json!({}));
    assert_eq!(suggested["q_type"][0], "배송 지연");
    assert_eq!(call(&app, "classify", json!({ "limit": 50 }))["done"], 5);
    let ai = store.ai("phone:P4").unwrap();
    assert_eq!(ai.q_type.as_deref(), Some("환불 요청"));
    assert_eq!(
        ai.customer_type, None,
        "a value outside the list is dropped"
    );
    assert_eq!(ai.angry, Some(true));

    // A person's fix survives the next model run.
    call(
        &app,
        "fix_ai",
        json!({ "id": "phone:P4", "field": "q_type", "value": "배송 지연" }),
    );
    store
        .conn()
        .unwrap()
        .execute("UPDATE cx_ai SET at = ''", [])
        .unwrap();
    call(&app, "classify", json!({ "limit": 50 }));
    assert_eq!(
        store.ai("phone:P4").unwrap().q_type.as_deref(),
        Some("배송 지연")
    );

    let period = json!({ "preset": "custom", "from": "2026-12-14", "to": "2026-12-16" });
    let k = call(&app, "kpis", period.clone());
    let cur = &k["cur"];
    assert_eq!(cur["inbound"], 5); // P3 is outbound
    assert_eq!(cur["outbound"], 1);
    assert_eq!(k["prev"]["from"], "2026-12-11");
    assert_eq!(k["prev"]["to"], "2026-12-13");
    // Answered: P1, P4, C1, C2 of 5 inbound.
    assert_eq!(cur["answer_rate"], 80.0);
    // Phone handling is call time: P1 5 min, P4 10 min; chats 30 and 60 minutes; P2 missed has none.
    assert_eq!(cur["handle"], 26.25);
    assert_eq!(cur["handle_total"], 105.0);

    // The data section's inquiry metrics read the same columns and give the same values.
    let q = |id: &str| -> Option<f64> {
        let v = data
            .handle("call", &json!({ "method": "query", "args": { "metric": id, "from": "2026-12-14", "to": "2026-12-16", "grain": "day" } }))
            .unwrap();
        v["total"].as_f64()
    };
    let close = |a: Option<f64>, b: Option<f64>| (a.unwrap() - b.unwrap()).abs() < 1e-5;
    for (metric, key) in [
        ("cx_inquiries", "inbound"),
        ("cx_answer_rate", "answer_rate"),
        ("cx_frt", "frt"),
        ("cx_handle", "handle"),
        ("cx_resolve", "resolve"),
        ("cx_cost", "cost"),
        ("cx_csat", "csat"),
        ("cx_angry_rate", "angry_rate"),
        ("cx_recontact_rate", "recontact_rate"),
    ] {
        assert!(
            close(q(metric), cur[key].as_f64()),
            "{metric}: {:?} vs {}",
            q(metric),
            cur[key]
        );
    }

    // VOC, agents and the overview add up to the same totals.
    let voc = call(
        &app,
        "voc",
        json!({ "preset": "custom", "from": "2026-12-14", "to": "2026-12-16", "axis": "q_type", "sort": "tickets" }),
    );
    let sum: i64 = voc["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["cur"]["inbound"].as_i64().unwrap())
        .sum();
    assert_eq!(sum + voc["unclassified"].as_i64().unwrap(), 5);
    let handle: f64 = voc["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["cur"]["handle_total"].as_f64().unwrap())
        .sum();
    assert_eq!(handle, 105.0);
    // The list under a type row counts the same conversations as the row.
    for r in voc["rows"].as_array().unwrap() {
        let list = call(
            &app,
            "tickets",
            json!({ "preset": "custom", "from": "2026-12-14", "to": "2026-12-16", "types": [["q_type", r["value"]]], "inbound_only": true }),
        );
        assert_eq!(list["total"], r["cur"]["inbound"]);
    }
    let ag = call(&app, "agents", period.clone());
    assert_eq!(ag["cur"], k["cur"]);
    let by_person: i64 = ag["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["cur"]["inbound"].as_i64().unwrap())
        .sum();
    assert_eq!(by_person, 4, "the missed call has no agent");
    let share: f64 = ag["channels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["share"].as_f64().unwrap())
        .sum();
    assert!((share - 100.0).abs() < 1e-9);
    let sum_view = call(&app, "summary", period.clone());
    assert_eq!(sum_view["inbound"]["cur"], k["cur"]);
    assert_eq!(sum_view["inbound"]["delta"], k["delta"]);
    let first = &sum_view["categories"][0];
    let row = voc["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["value"] == first["value"])
        .unwrap();
    assert_eq!(first["cur"], row["cur"]);

    // Keywords: one change formula, and a spike needs the minimum count.
    let kw = call(&app, "keywords", period.clone());
    let delay = kw["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["keyword"] == "배송 지연")
        .unwrap();
    assert_eq!(delay["cur"], 3);
    assert_eq!(delay["spike"], false, "3 is under the minimum of 10");
    call(
        &app,
        "save_settings",
        json!({ "settings": { "spike_min": 2 } }),
    );
    let kw = call(&app, "keywords", period.clone());
    assert!(
        kw["spikes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["keyword"] == "배송 지연")
    );

    // Changing the close rule or the cost moves every derived value at once.
    call(
        &app,
        "save_settings",
        json!({ "settings": { "labor_cost": 0 } }),
    );
    assert_eq!(call(&app, "kpis", period.clone())["cur"]["cost"], 0.0);
    assert_eq!(q("cx_cost"), Some(0.0));
}

#[test]
fn quality_edits_stay_and_exports_mask_contacts() {
    let (app, _data, d) = setup("qa");
    call(
        &app,
        "import_csv",
        json!({ "text": PHONE, "source": "phone" }),
    );
    assert_eq!(call_err(&app, "run_qa", json!({})), "error.need_criteria");
    let criteria = json!({ "items": [
        { "id": "greet", "name": "인사", "rule": "첫 인사", "weight": 10 },
        { "id": "care", "name": "공감", "rule": "사과", "weight": 30, "good": "기다리시게 해서 죄송합니다", "bands": "0: 없음, 15: 형식만, 30: 상황에 맞음" }
    ], "forbidden": ["규정상 안 됩니다"], "penalty": 10 });
    let v = call(&app, "save_qa_criteria", json!({ "criteria": criteria }));
    assert_eq!(v["criteria"]["version"], 1);
    call(&app, "run_qa", json!({ "id": "phone:P1" }));
    let t = call(&app, "ticket", json!({ "id": "phone:P1" }));
    // (10 + 15) / 40 x 100 = 62.5, minus 10 for the phrase.
    assert_eq!(t["qa"]["total"], 52.5);
    let care = t["qa"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["criterion"] == "care")
        .unwrap()
        .clone();
    assert_eq!(care["evidence"], json!([2]), "line 99 does not exist");
    assert_eq!(t["messages"][1]["seq"], 2);

    assert_eq!(
        call_err(
            &app,
            "edit_qa",
            json!({ "id": "phone:P1", "criterion": "care", "score": 30 })
        ),
        "error.need_reason"
    );
    let e = call(
        &app,
        "edit_qa",
        json!({ "id": "phone:P1", "criterion": "care", "score": 30, "reason": "재고 확인 중이라 맞는 안내" }),
    );
    assert_eq!(e["total"], 90.0);
    // Checking again (even after a criteria change) keeps the person's score and its record.
    call(
        &app,
        "save_qa_criteria",
        json!({ "criteria": { "items": [
        { "id": "greet", "name": "인사", "rule": "첫 인사와 끝인사", "weight": 10 },
        { "id": "care", "name": "공감", "rule": "사과", "weight": 30 } ], "forbidden": ["규정상 안 됩니다"], "penalty": 10 } }),
    );
    assert_eq!(
        call(&app, "qa_criteria", json!({}))["criteria"]["version"],
        2
    );
    call(&app, "run_qa", json!({ "id": "phone:P1" }));
    let t = call(&app, "ticket", json!({ "id": "phone:P1" }));
    let care = t["qa"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["criterion"] == "care")
        .unwrap()
        .clone();
    assert_eq!(care["score"], 30.0);
    assert_eq!(care["edited"], true);
    assert_eq!(care["model_score"], 15.0);
    assert_eq!(t["qa"]["version"], 2);
    assert_eq!(t["edits"].as_array().unwrap().len(), 1);
    assert_eq!(t["edits"][0]["before"], 15.0);

    let ex = call(
        &app,
        "export",
        json!({ "preset": "custom", "from": "2026-12-14", "to": "2026-12-16" }),
    );
    let text = std::fs::read_to_string(ex["path"].as_str().unwrap()).unwrap();
    assert!(
        ex["path"]
            .as_str()
            .unwrap()
            .starts_with(d.to_str().unwrap())
    );
    assert!(!text.contains("홍길동") && text.contains("홍*동"));
    assert!(!text.contains("010-1234-5678") && text.contains("010-****-5678"));
    let full = call(
        &app,
        "export",
        json!({ "preset": "custom", "from": "2026-12-14", "to": "2026-12-16", "contacts": true }),
    );
    assert!(
        std::fs::read_to_string(full["path"].as_str().unwrap())
            .unwrap()
            .contains("홍길동")
    );
}

#[test]
fn ltv_loss_needs_orders_and_counts_churn_and_refunds() {
    let (app, _data, _d) = setup("ltv");
    call(
        &app,
        "import_csv",
        json!({ "text": PHONE, "source": "phone" }),
    );
    call(
        &app,
        "save_types",
        json!({ "q_type": ["배송 지연", "환불 요청"], "service_type": ["배송"], "customer_type": [] }),
    );
    call(&app, "classify", json!({ "limit": 50 }));
    let period =
        json!({ "preset": "custom", "from": "2026-12-14", "to": "2026-12-16", "sort": "ltv" });
    let v = call(&app, "voc", period.clone());
    assert_eq!(v["has_orders"], false);
    assert!(v["rows"][0]["ltv"].is_null());
    // 홍길동 (P1, delivery) bought twice before and never since: churned at an average of 30,000.
    // 박영희 (P4, refund) had an order refunded three days after the call and ordered again after it.
    let orders = "주문번호,고객,주문일,결제금액,환불여부
O1,010-1234-5678,2026-11-01,20000,
O2,010-1234-5678,2026-12-01,40000,
O3,010-4444-5555,2026-12-10,50000,
O4,010-4444-5555,2026-12-19,50000,Y
O5,010-4444-5555,2026-12-20,10000,
";
    assert_eq!(
        call(&app, "import_orders", json!({ "text": orders }))["orders"],
        5
    );
    // The calls are a week old: with the default 90 days nobody is gone yet, only watched.
    let v = call(&app, "voc", period.clone());
    let rows = v["rows"].as_array().unwrap();
    let delay = rows.iter().find(|r| r["value"] == "배송 지연").unwrap();
    assert_eq!(
        (
            delay["ltv"]["churned"].as_i64(),
            delay["ltv"]["watching"].as_i64()
        ),
        (Some(0), Some(1))
    );
    call(
        &app,
        "save_settings",
        json!({ "settings": { "ltv_days": 5 } }),
    );
    let v = call(&app, "voc", period);
    let rows = v["rows"].as_array().unwrap();
    let delay = rows.iter().find(|r| r["value"] == "배송 지연").unwrap();
    assert_eq!(delay["ltv"]["churned"], 1);
    assert_eq!(delay["ltv"]["loss"], 30000.0);
    let refund = rows.iter().find(|r| r["value"] == "환불 요청").unwrap();
    assert_eq!(refund["ltv"]["churned"], 0);
    assert_eq!(refund["ltv"]["refunds"], 50000.0);
    assert_eq!(rows[0]["value"], "환불 요청", "sorted by loss");
}

// ---------- help desks with fixed responses ----------

struct FakeHttp {
    answers: Mutex<Vec<(String, u16, Option<u64>, String)>>,
    seen: Mutex<Vec<(String, Vec<(String, String)>)>>,
}

impl FakeHttp {
    fn new(list: Vec<(&str, u16, Option<u64>, Value)>) -> Self {
        FakeHttp {
            answers: Mutex::new(
                list.into_iter()
                    .map(|(p, s, r, b)| (p.to_string(), s, r, b.to_string()))
                    .collect(),
            ),
            seen: Mutex::new(vec![]),
        }
    }
    fn urls(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|x| x.0.clone())
            .collect()
    }
}

impl Http for FakeHttp {
    fn get(&self, url: &str, headers: &[(String, String)]) -> Result<Resp, String> {
        self.seen
            .lock()
            .unwrap()
            .push((url.to_string(), headers.to_vec()));
        let mut a = self.answers.lock().unwrap();
        let i = a
            .iter()
            .position(|(p, ..)| url.contains(p.as_str()))
            .unwrap_or_else(|| panic!("no answer for {url}"));
        let (_, status, retry_after, body) = a.remove(i);
        Ok(Resp {
            status,
            retry_after,
            body,
        })
    }
}

fn store_in(name: &str) -> crate::cx::store::Store {
    let d = dir(name);
    crate::cx::store::Store::new(&d, &d.join("customer_service.sqlite"))
}

fn ms(s: &str) -> i64 {
    crate::cx::util::to_unix(crate::cx::util::parse(s).unwrap()) * 1000
}

#[test]
fn channel_talk_pages_waits_on_429_and_resumes() {
    let store = store_in("ct");
    let chat = |id: &str, at: &str, medium: &str| {
        json!({ "id": id, "userId": "u1", "state": "closed", "createdAt": ms(at), "updatedAt": ms(at), "closedAt": ms(at) + 600_000,
            "firstRepliedAtAfterOpen": ms(at) + 120_000, "assigneeId": "m1", "source": { "medium": { "mediumType": medium } }, "tags": ["배송"] })
    };
    let msgs = json!({ "messages": [
        { "personType": "user", "createdAt": ms("2026-12-20T09:00:00"), "plainText": "배송 언제 와요" },
        { "personType": "bot", "createdAt": ms("2026-12-20T09:00:05"), "plainText": "잠시만요" },
        { "personType": "manager", "personId": "m1", "createdAt": ms("2026-12-20T09:02:00"), "plainText": "확인해 드릴게요" } ] });
    let http = FakeHttp::new(vec![
        (
            "/managers",
            200,
            None,
            json!({ "managers": [{ "id": "m1", "name": "김하늘" }, { "id": "bot", "name": "서포트봇" }] }),
        ),
        (
            "state=closed",
            200,
            None,
            json!({ "userChats": [chat("a", "2026-12-20T09:00:00", "app"), chat("b", "2026-12-20T08:00:00", "kakao")], "users": [{ "id": "u1", "name": "홍길동", "profile": { "mobileNumber": "+821012345678" } }], "next": "tok1" }),
        ),
        ("/user-chats/a/messages", 200, None, msgs.clone()),
        ("/user-chats/b/messages", 200, None, msgs.clone()),
        // The next page is rate limited: the run stops and keeps its place.
        ("since=tok1", 429, Some(7), json!({})),
    ]);
    let creds = Creds {
        key: "k".into(),
        secret: "s".into(),
        ..Default::default()
    };
    let mut c = Connector {
        kind: "channeltalk".into(),
        enabled: true,
        first_days: 3650,
        ..Default::default()
    };
    let run = connect::run(&store, &http, &creds, &mut c, true, 10);
    assert_eq!(run.status, "rate_wait");
    assert_eq!(run.new_rows, 2);
    assert_eq!(c.status, "rate_wait");
    assert!(c.next_at.is_some());
    assert_eq!(c.cursor["next"], "tok1");
    let seen = http.seen.lock().unwrap().clone();
    assert!(
        seen[0]
            .1
            .iter()
            .any(|(k, v)| k == "x-access-key" && v == "k")
    );
    assert!(
        seen.iter().all(|(u, _)| !u.contains('@')),
        "no credentials in addresses"
    );
    let kakao = store
        .conn()
        .unwrap()
        .query_row(
            "SELECT channel, end_agent, first_speaker FROM cx_tickets WHERE id = 'channeltalk:b'",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        kakao,
        ("kakao".into(), "channeltalk:m1".into(), "customer".into())
    );
    assert_eq!(store.messages("channeltalk:a").len(), 3);

    // Resume: same cursor, the closed list ends, the open list is empty; the high-water mark is saved.
    let http = FakeHttp::new(vec![
        (
            "since=tok1",
            200,
            None,
            json!({ "userChats": [chat("c", "2026-12-19T09:00:00", "app")], "next": null }),
        ),
        ("/user-chats/c/messages", 200, None, msgs.clone()),
        ("state=opened", 200, None, json!({ "userChats": [] })),
        ("state=snoozed", 200, None, json!({ "userChats": [] })),
    ]);
    c.next_at = None;
    let run = connect::run(&store, &http, &creds, &mut c, false, 10);
    assert_eq!(run.status, "done");
    assert_eq!(run.new_rows, 1);
    assert_eq!(c.status, "ok");
    assert_eq!(c.cursor["high"], "2026-12-20T09:00:00");
    // The next sync stops at the first chat it already has.
    let http = FakeHttp::new(vec![
        ("/managers", 200, None, json!({ "managers": [] })),
        (
            "state=closed",
            200,
            None,
            json!({ "userChats": [chat("d", "2026-12-21T09:00:00", "app"), chat("a", "2026-12-20T09:00:00", "app")], "next": "tok9" }),
        ),
        ("/user-chats/d/messages", 200, None, msgs),
        ("state=opened", 200, None, json!({ "userChats": [] })),
        ("state=snoozed", 200, None, json!({ "userChats": [] })),
    ]);
    let run = connect::run(&store, &http, &creds, &mut c, false, 10);
    assert_eq!((run.status.as_str(), run.new_rows), ("done", 1));
    assert!(!http.urls().iter().any(|u| u.contains("since=tok9")));
    // Bad keys: failed with a key, never the response or the keys.
    let http = FakeHttp::new(vec![(
        "/managers",
        401,
        None,
        json!({ "message": "secret k s" }),
    )]);
    let mut c2 = Connector {
        kind: "channeltalk".into(),
        enabled: true,
        ..Default::default()
    };
    let run = connect::run(&store, &http, &creds, &mut c2, true, 10);
    assert_eq!(run.error.as_deref(), Some("error.auth"));
    assert_eq!(store.runs("channeltalk", 10).len(), 4);
}

#[test]
fn zendesk_follows_the_cursor_and_removes_deleted_tickets() {
    let store = store_in("zd");
    let creds = Creds {
        domain: "shop".into(),
        email: "cs@shop.kr".into(),
        key: "tok".into(),
        ..Default::default()
    };
    let users = json!([{ "id": 1, "name": "홍길동", "email": "hong@x.kr", "role": "end-user" }, { "id": 9, "name": "김하늘", "role": "agent" }]);
    let t = |id: i64, status: &str, updated: &str| {
        json!({ "id": id, "status": status, "created_at": "2026-12-20T00:00:00Z", "updated_at": updated,
        "requester_id": 1, "submitter_id": 1, "assignee_id": 9, "via": { "channel": "email" }, "subject": "배송 문의", "tags": ["vip"],
        "satisfaction_rating": { "score": "good" } })
    };
    let comments = json!({ "comments": [{ "author_id": 1, "plain_body": "배송 언제요", "created_at": "2026-12-20T00:00:00Z", "public": true },
        { "author_id": 9, "plain_body": "내일 와요", "created_at": "2026-12-20T00:30:00Z", "public": true },
        { "author_id": 9, "plain_body": "내부 메모", "created_at": "2026-12-20T00:31:00Z", "public": false }] });
    let http = FakeHttp::new(vec![
        (
            "start_time=",
            200,
            None,
            json!({ "tickets": [t(1, "solved", "2026-12-20T01:00:00Z"), t(2, "open", "2026-12-20T01:00:00Z")],
            "metric_sets": [{ "ticket_id": 1, "reply_time_in_minutes": { "calendar": 30 }, "solved_at": "2026-12-20T01:00:00Z", "reopens": 1 }],
            "users": users, "after_cursor": "C1", "end_of_stream": false }),
        ),
        ("/tickets/1/comments", 200, None, comments.clone()),
        ("/tickets/2/comments", 200, None, comments.clone()),
        ("cursor=C1", 429, Some(60), json!({})),
    ]);
    let mut c = Connector {
        kind: "zendesk".into(),
        enabled: true,
        ..Default::default()
    };
    let run = connect::run(&store, &http, &creds, &mut c, true, 10);
    assert_eq!((run.status.as_str(), run.new_rows), ("rate_wait", 2));
    let auth = http.seen.lock().unwrap()[0].1[0].clone();
    assert_eq!(
        auth.1,
        format!("Basic {}", crate::cx::util::base64(b"cs@shop.kr/token:tok"))
    );
    assert!(http.urls()[0].starts_with(
        "https://shop.zendesk.com/api/v2/incremental/tickets/cursor.json?per_page=100&start_time="
    ));
    let row = store
        .conn()
        .unwrap()
        .query_row(
            "SELECT frt_min, csat, reopens, recontact FROM cx_tickets WHERE id = 'zendesk:1'",
            [],
            |r| {
                Ok((
                    r.get::<_, f64>(0)?,
                    r.get::<_, f64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(row, (30.0, 5.0, 1, 1));
    assert_eq!(
        store.messages("zendesk:1").len(),
        2,
        "private notes are left out"
    );
    // Resume from the cursor: ticket 1 changed, ticket 2 was deleted.
    c.next_at = None;
    let http = FakeHttp::new(vec![
        (
            "cursor=C1",
            200,
            None,
            json!({ "tickets": [t(1, "closed", "2026-12-21T01:00:00Z"), { "id": 2, "status": "deleted" }], "users": users, "after_cursor": "C2", "end_of_stream": true }),
        ),
        ("/tickets/1/comments", 200, None, comments),
    ]);
    let run = connect::run(&store, &http, &creds, &mut c, false, 10);
    assert_eq!(
        (run.status.as_str(), run.new_rows, run.updated_rows),
        ("done", 0, 1)
    );
    assert_eq!(c.cursor["after"], "C2");
    assert_eq!(store.ticket_count(), 1);
}

#[test]
fn freshdesk_moves_updated_since_and_restarts_after_300_pages() {
    let store = store_in("fd");
    let creds = Creds {
        domain: "shop".into(),
        key: "KEY".into(),
        ..Default::default()
    };
    let t = |id: i64, updated: &str| {
        json!({ "id": id, "status": 5, "source": 7, "created_at": "2026-12-20T00:00:00Z", "updated_at": updated,
        "requester_id": 3, "responder_id": 4, "subject": "환불", "description_text": "환불해 주세요", "tags": [],
        "stats": { "first_responded_at": "2026-12-20T00:05:00Z", "closed_at": "2026-12-20T01:00:00Z" }, "requester": { "name": "고객", "email": "c@x.kr" } })
    };
    let conv = json!([{ "incoming": false, "user_id": 4, "body_text": "처리했습니다", "created_at": "2026-12-20T00:05:00Z" }]);
    // Page 300 is full: the next request starts at page 1 from the last update seen.
    let full: Vec<Value> = (0..100)
        .map(|i| t(1000 + i, &format!("2026-12-20T02:{:02}:00Z", i % 60)))
        .collect();
    let mut answers: Vec<(&str, u16, Option<u64>, Value)> =
        vec![("page=300", 200, None, json!(full)); 3];
    for _ in 0..100 {
        answers.push(("/conversations", 200, None, conv.clone()));
    }
    answers.push(("page=1&", 200, None, json!([t(7, "2026-12-21T00:00:00Z")])));
    answers.push(("/tickets/7/conversations", 200, None, conv.clone()));
    let http = FakeHttp::new(answers);
    let mut c = Connector {
        kind: "freshdesk".into(),
        enabled: true,
        cursor: json!({ "since": "2026-12-01T00:00:00Z", "page": 300 }),
        ..Default::default()
    };
    // A full page takes several runs: each pauses after the conversation calls one minute allows.
    let mut new_rows = 0;
    let mut runs = 0;
    loop {
        let run = connect::run(&store, &http, &creds, &mut c, runs == 0, 5);
        new_rows += run.new_rows;
        runs += 1;
        if run.status != "rate_wait" || runs > 10 {
            assert_eq!(run.status, "done");
            break;
        }
        c.next_at = None;
    }
    assert!(runs > 1);
    assert_eq!(new_rows, 101);
    let urls = http.urls();
    let restart = urls.iter().find(|u| u.contains("page=1&")).unwrap();
    assert!(
        restart.contains("updated_since=2026-12-20T02%3A39%3A00Z"),
        "{restart}"
    );
    assert_eq!(c.cursor["since"], "2026-12-21T00:00:00Z");
    assert!(
        http.seen.lock().unwrap()[0].1[0]
            .1
            .ends_with(&crate::cx::util::base64(b"KEY:X"))
    );
    let frt: f64 = store
        .conn()
        .unwrap()
        .query_row(
            "SELECT frt_min FROM cx_tickets WHERE id = 'freshdesk:7'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(frt, 5.0);
    // A step that waits takes nothing.
    let http = FakeHttp::new(vec![("updated_since", 429, Some(30), json!({}))]);
    match connect::freshdesk::Freshdesk.step(&http, &creds, &c.cursor, now_local()) {
        Ok(Step::Wait(30)) => {}
        _ => panic!("expected a wait"),
    }
    let _ = Scope::default();
}

// ---------- alerts that watch conversations ----------

struct FakeFacts(Vec<Value>);

impl crate::alert::cx::Facts for FakeFacts {
    fn facts(&self, args: Value) -> Result<Value, String> {
        Ok(match args["kind"].as_str() {
            Some("angry") => {
                json!({ "tickets": self.0.iter().filter(|t| t["seen"].as_str() > args["since"].as_str()).cloned().collect::<Vec<_>>() })
            }
            _ => json!({ "rows": [
                { "keyword": "배송 지연", "cur": 30, "prev": 10, "delta": 200.0, "spike": args["spike_min"].as_i64() <= Some(30) },
                { "keyword": "환불", "cur": 5, "prev": 5, "delta": 0.0, "spike": false } ] }),
        })
    }
    fn report(&self, args: Value) -> Result<Value, String> {
        Ok(
            json!({ "lines": [format!("{}~{} {}", args["from"].as_str().unwrap(), args["to"].as_str().unwrap(), args["include"][0].as_str().unwrap())] }),
        )
    }
}

struct NoMetrics;

impl crate::alert::engine::Metrics for NoMetrics {
    fn query(&self, _: Value) -> Result<Value, String> {
        Ok(json!({ "series": [], "total": null }))
    }
    fn metric(&self, _: &str) -> Result<Value, String> {
        Err("error.not_found".into())
    }
}

#[test]
fn angry_and_keyword_alerts_and_monthly_reports() {
    use crate::alert::model::Rule;
    use chrono::TimeZone;
    let texts = crate::text::Texts::load(std::path::Path::new(env!("CARGO_MANIFEST_DIR")), "alert");
    let w = crate::alert::engine::Writer {
        texts: &texts,
        lang: "ko",
    };
    let now = chrono::Utc.with_ymd_and_hms(2026, 12, 21, 3, 0, 0).unwrap();
    let mut rule = Rule {
        kind: "angry".into(),
        name: "화난 고객".into(),
        timezone: "Asia/Seoul".into(),
        created_at: "2026-12-20T00:00:00".into(),
        ..Default::default()
    };
    rule.validate().unwrap();
    assert_eq!(rule.check, "instant");
    assert!(rule.metrics.is_empty());
    let facts = FakeFacts(vec![
        json!({ "id": "a", "channel": "kakao", "summary": "환불 안 해주면 신고", "seen": "2026-12-21T11:00:00" }),
    ]);
    let out = crate::alert::cx::evaluate(
        &rule,
        &facts,
        &NoMetrics,
        &w,
        &crate::alert::engine::NoSummary,
        now,
        "x",
    );
    assert_eq!(out.outcome, "alert");
    assert_eq!(out.period, "angry:a");
    assert_eq!(
        out.alert.unwrap().summary,
        vec!["카카오톡: 환불 안 해주면 신고".to_string()]
    );
    // Seen since the last run: nothing new.
    rule.last_run = Some(crate::alert::model::LastRun {
        at: "2026-12-21T12:00:00".into(),
        ..Default::default()
    });
    assert_eq!(
        crate::alert::cx::evaluate(
            &rule,
            &facts,
            &NoMetrics,
            &w,
            &crate::alert::engine::NoSummary,
            now,
            "x"
        )
        .outcome,
        "ok"
    );

    let mut spike = Rule {
        kind: "keyword_spike".into(),
        name: "급증".into(),
        check: "daily".into(),
        kw_min: 20,
        ..Default::default()
    };
    spike.validate().unwrap();
    let out = crate::alert::cx::evaluate(
        &spike,
        &facts,
        &NoMetrics,
        &w,
        &crate::alert::engine::NoSummary,
        now,
        "x",
    );
    assert_eq!(out.outcome, "alert");
    assert_eq!(
        out.alert.unwrap().summary,
        vec!["배송 지연 30건, +200%".to_string()]
    );
    spike.kw_min = 50;
    assert_eq!(
        crate::alert::cx::evaluate(
            &spike,
            &facts,
            &NoMetrics,
            &w,
            &crate::alert::engine::NoSummary,
            now,
            "x"
        )
        .outcome,
        "ok"
    );
    // Monthly reports need no metric when they include CX parts, and cover the whole last month.
    let mut report = Rule {
        kind: "report".into(),
        name: "월간".into(),
        check: "monthly".into(),
        include: vec!["staffing".into(), "nope".into()],
        ..Default::default()
    };
    report.validate().unwrap();
    assert_eq!(report.include, vec!["staffing".to_string()]);
    assert_eq!(report.grain, "month");
    let local = chrono::NaiveDate::from_ymd_opt(2026, 12, 1)
        .unwrap()
        .and_hms_opt(9, 30, 0)
        .unwrap();
    assert_eq!(
        crate::alert::engine::slot(&report, local).as_deref(),
        Some("2026-12-01")
    );
    assert_eq!(
        crate::alert::engine::slot(&report, local + chrono::Duration::days(1)),
        None
    );
    assert_eq!(
        crate::alert::cx::report_lines(&report, &facts, "ko", local),
        vec!["2026-11-01~2026-11-30 staffing".to_string()]
    );
    report.check = "quarterly".into();
    let feb = chrono::NaiveDate::from_ymd_opt(2027, 1, 1)
        .unwrap()
        .and_hms_opt(9, 30, 0)
        .unwrap();
    assert_eq!(
        crate::alert::cx::report_lines(&report, &facts, "ko", feb),
        vec!["2026-10-01~2026-12-31 staffing".to_string()]
    );
    assert!(
        Rule {
            kind: "anomaly".into(),
            check: "monthly".into(),
            metrics: vec!["m".into()],
            ..Default::default()
        }
        .validate()
        .is_err()
    );
}

struct FakeTasks {
    calls: Mutex<Vec<(String, Value)>>,
    refuse: Mutex<bool>,
    /// What the next captures answer instead of a ref.
    capture: Mutex<Option<Result<Value, String>>>,
    /// What searches answer.
    search: Mutex<Value>,
}

impl FakeTasks {
    fn new() -> Arc<Self> {
        Arc::new(FakeTasks {
            calls: Mutex::new(vec![]),
            refuse: Mutex::new(false),
            capture: Mutex::new(None),
            search: Mutex::new(json!({ "tasks": [] })),
        })
    }
    fn take(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }
}

impl crate::cx::app::TaskHost for FakeTasks {
    fn call(&self, method: &str, args: Value) -> Result<Value, String> {
        if *self.refuse.lock().unwrap() {
            return Err("Forbidden: tasks:write".into());
        }
        let mut c = self.calls.lock().unwrap();
        c.push((method.to_string(), args));
        if method == "app.search" {
            return Ok(self.search.lock().unwrap().clone());
        }
        if method == "app.capture"
            && let Some(r) = self.capture.lock().unwrap().clone()
        {
            return r;
        }
        Ok(json!({ "ref": format!("TASK-{}", c.len()) }))
    }
}

#[test]
fn conversations_become_my_tasks_once_and_follow_their_state() {
    let (app, _data, _d) = setup("tasks");
    let tasks = FakeTasks::new();
    app.set_task_host(tasks.clone());
    let store = app.store();
    let at = now_local();
    let ago = |m: i64| crate::cx::util::fmt(at - chrono::Duration::minutes(m));
    store
        .save_person(&Person {
            id: "p1".into(),
            name: "김하늘".into(),
            affiliation: "inhouse".into(),
            ..Default::default()
        })
        .unwrap();
    for (name, person) in [("김하늘", "p1"), ("이준호", "")] {
        store
            .upsert_accounts(&[Account {
                id: format!("csv:{name}"),
                source: "csv".into(),
                ext_id: name.into(),
                name: name.into(),
                kind: "agent".into(),
                person: person.into(),
                ..Default::default()
            }])
            .unwrap();
    }
    store
        .save_person(&Person {
            id: "p2".into(),
            name: "이준호".into(),
            affiliation: "inhouse".into(),
            ..Default::default()
        })
        .unwrap();
    store
        .link_account("csv:이준호", "p2", "agent", false)
        .unwrap();
    call(&app, "set_me", json!({ "person": "p1" }));
    let open = |id: &str, agent: &str, channel: &str| {
        let mut t = ticket(id, &ago(60), Some(&ago(55)), None, channel, agent);
        t.last_message_at = Some(ago(5));
        t.updated_at = ago(5);
        (
            t,
            vec![Message {
                at: ago(60),
                sender: "customer".into(),
                account: String::new(),
                text: format!("배송 문의 {id}"),
            }],
        )
    };
    store
        .upsert(
            &[
                open("A", "김하늘", "chat"),
                open("B", "", "chat"),
                open("C", "", "chat"),
                open("D", "이준호", "chat"),
            ],
            at,
        )
        .unwrap();
    call(
        &app,
        "fix_ai",
        json!({ "id": "csv:B", "field": "angry", "value": true }),
    );

    // Default rules: my open conversation, and the angry one nobody answers.
    let r = call(&app, "run_tasks", json!({}));
    let made = tasks.take();
    assert_eq!(made.len(), 2, "{made:?}");
    assert!(made.iter().all(|(m, _)| m == "app.capture"));
    let angry = made
        .iter()
        .find(|(_, a)| a["priority_level"] == "urgent")
        .unwrap();
    assert!(angry.1["due"].is_string());
    let body = angry.1["body"].as_str().unwrap();
    assert!(body.contains("이전 문의 0건"), "{body}");
    assert!(
        body.contains("기한: ") && body.contains("연결 키: cx:csv:B"),
        "{body}"
    );
    assert_eq!(r["open"], 2);
    assert_eq!(r["today"], 2);
    let view = call(&app, "task_rules", json!({}));
    assert_eq!(view["default"], true);
    assert_eq!(view["rules"][0]["today"], 1);
    assert!(view["rules"][0]["last_run"].is_string());

    // The same conversations again: nothing new, nothing sent.
    call(&app, "run_tasks", json!({}));
    assert!(tasks.take().is_empty());

    // A change goes to the same task, only the fields that changed.
    call(
        &app,
        "fix_ai",
        json!({ "id": "csv:A", "field": "q_type", "value": "배송 지연" }),
    );
    call(&app, "run_tasks", json!({}));
    let up = tasks.take();
    assert_eq!(up.len(), 1, "{up:?}");
    assert_eq!(up[0].0, "app.update");
    assert!(up[0].1["ref"].is_string() && up[0].1["title"].as_str().unwrap().contains("배송 지연"));
    assert!(up[0].1.get("priority_level").is_none());

    // Closed: the task is done. Reopened: back to todo.
    let mut a = open("A", "김하늘", "chat");
    a.0.closed_at = Some(ago(2));
    a.0.updated_at = ago(2);
    store.upsert(&[a], at).unwrap();
    call(&app, "run_tasks", json!({}));
    let mv = tasks.take();
    assert_eq!(mv.len(), 1, "{mv:?}");
    assert_eq!(
        (mv[0].0.as_str(), mv[0].1["status"].as_str()),
        ("app.move", Some("done"))
    );
    let mut a = open("A", "김하늘", "chat");
    a.0.reopens = 1;
    a.0.updated_at = ago(1);
    a.0.last_message_at = Some(ago(1));
    store.upsert(&[a], at).unwrap();
    call(&app, "run_tasks", json!({}));
    let mv = tasks.take();
    assert!(
        mv.iter()
            .any(|(m, a)| m == "app.move" && a["status"] == "todo"),
        "{mv:?}"
    );

    // My own rule: only Kakao conversations, with a project and a due date.
    call(
        &app,
        "save_task_rules",
        json!({ "rules": [{ "name": "카카오", "channels": ["kakao"], "priority": "high", "due_hours": 24, "project": "CS" }] }),
    );
    store
        .upsert(&[open("E", "", "kakao"), open("F", "", "chat")], at)
        .unwrap();
    call(&app, "run_tasks", json!({}));
    let made = tasks.take();
    let caps: Vec<&Value> = made
        .iter()
        .filter(|(m, _)| m == "app.capture")
        .map(|(_, a)| a)
        .collect();
    assert_eq!(caps.len(), 1, "{made:?}");
    assert_eq!(caps[0]["project"], "CS");
    assert_eq!(caps[0]["priority_level"], "high");
    assert!(caps[0]["title"].as_str().unwrap().contains("배송 문의 E"));

    // Waiting and tag conditions.
    let mut rule = crate::cx::tasks::TaskRule {
        wait_min: 30.0,
        ..Default::default()
    };
    let f = crate::cx::tasks::Facts {
        wait_min: Some(10.0),
        ..Default::default()
    };
    assert!(!rule.matches(&f));
    rule.wait_min = 5.0;
    assert!(rule.matches(&f));
    rule.tags = vec!["vip".into()];
    assert!(!rule.matches(&f));
}

#[test]
fn a_refused_task_scope_shows_an_error_and_syncs_go_on() {
    let (app, _data, _d) = setup("tasks-refused");
    let tasks = FakeTasks::new();
    *tasks.refuse.lock().unwrap() = true;
    app.set_task_host(tasks.clone());
    let store = app.store();
    let at = now_local();
    let ago = |m: i64| crate::cx::util::fmt(at - chrono::Duration::minutes(m));
    let mut t = ticket("X", &ago(30), None, None, "chat", "");
    t.last_message_at = Some(ago(20));
    store.upsert(&[(t, vec![])], at).unwrap();
    call(
        &app,
        "fix_ai",
        json!({ "id": "csv:X", "field": "angry", "value": true }),
    );
    let r = call(&app, "run_tasks", json!({}));
    assert_eq!(r["state"]["error"], "error.task_forbidden");
    assert_eq!(r["rows"][0]["status"], "error");
    assert_eq!(r["open"], 0);
    // Collecting still works.
    assert_eq!(
        call(
            &app,
            "import_csv",
            json!({ "text": PHONE, "source": "phone" })
        )["new"],
        4
    );
    // Allowed again: the next pass makes the task.
    *tasks.refuse.lock().unwrap() = false;
    let r = call(&app, "run_tasks", json!({}));
    assert!(r["state"]["error"].is_null());
    assert_eq!(r["open"], 1);
    assert_eq!(tasks.take().len(), 1);
}

/// Tasks with a fake app: a time due, rules checked again, unknown refs waited for, masking and grounded drafts.
#[test]
fn tasks_keep_to_their_rules_and_never_make_a_second_task() {
    let (app, _data, _d) = setup("tasks-r2");
    let tasks = FakeTasks::new();
    app.set_task_host(tasks.clone());
    let store = app.store();
    let at = now_local();
    let ago = |m: i64| crate::cx::util::fmt(at - chrono::Duration::minutes(m));
    for (id, name) in [("p1", "김하늘"), ("p2", "이준호")] {
        store
            .save_person(&Person {
                id: id.into(),
                name: name.into(),
                affiliation: "inhouse".into(),
                ..Default::default()
            })
            .unwrap();
        store
            .upsert_accounts(&[Account {
                id: format!("csv:{name}"),
                source: "csv".into(),
                ext_id: name.into(),
                name: name.into(),
                kind: "agent".into(),
                ..Default::default()
            }])
            .unwrap();
        store
            .link_account(&format!("csv:{name}"), id, "agent", false)
            .unwrap();
    }
    call(&app, "set_me", json!({ "person": "p1" }));
    app.set_docs_hook(Arc::new(|_q: &str| {
        vec![
            json!({ "source": "FAQ.md", "loc": "교환", "text": "사이즈 교환은 1회 무료예요. 회수 기사님이 방문해요." }),
            json!({ "source": "FAQ.md", "loc": "환불", "text": "부분 환불 금액은 쿠폰 할인을 뺀 금액이에요." }),
        ]
    }));
    let conv = |id: &str, created: i64, updated: i64, agent: &str, text: &str| {
        let mut t = ticket(id, &ago(created), None, None, "chat", agent);
        t.updated_at = ago(updated);
        t.last_message_at = Some(ago(updated));
        t.customer_name = Some("홍길동".into());
        (
            t,
            vec![Message {
                at: ago(created),
                sender: "customer".into(),
                account: String::new(),
                text: text.into(),
            }],
        )
    };

    // A conversation from ten days ago that moved five minutes ago is picked up.
    // The draft rests on the refund passage only when the question is about it.
    store
        .upsert(
            &[
                conv(
                    "OLD",
                    14_400,
                    5,
                    "김하늘",
                    "부분 환불 금액이 이상해요. 010-1234-5678 로 연락 주세요",
                ),
                conv("SHIP", 30, 5, "김하늘", "교환 배송비는 누가 내나요"),
            ],
            at,
        )
        .unwrap();
    call(
        &app,
        "save_task_rules",
        json!({ "rules": [{ "id": "mine", "mine": true, "priority": "urgent", "due_hours": 4 }] }),
    );
    call(&app, "run_tasks", json!({}));
    let made = tasks.take();
    assert_eq!(made.len(), 2, "{made:?}");
    let body_of = |text: &str| {
        made.iter()
            .find(|(_, a)| a["title"].as_str().unwrap().contains(text))
            .map(|(_, a)| a["body"].as_str().unwrap().to_string())
            .unwrap()
    };
    let refund = body_of("부분 환불");
    assert!(refund.contains("근거: FAQ.md 환불"), "{refund}");
    assert!(refund.contains("쿠폰 할인"), "{refund}");
    assert!(
        !refund.contains("홍길동") && refund.contains("홍*동"),
        "{refund}"
    );
    let refund_title = made
        .iter()
        .find(|(_, a)| a["title"].as_str().unwrap().contains("부분 환불"))
        .unwrap()
        .1["title"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        !refund_title.contains("1234") && refund_title.contains("010-****"),
        "{refund_title}"
    );
    let ship = body_of("교환 배송비");
    assert!(
        !ship.contains("답변 초안") && !ship.contains("근거:"),
        "{ship}"
    );

    // The old one was due four hours after it came in: overdue now, even on the same day for the app.
    let r = call(&app, "auto_tasks", json!({}));
    let old = r["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["ticket"] == "csv:OLD")
        .unwrap()
        .clone();
    assert_eq!(old["status"], "late", "{old}");
    assert_eq!(old["at"], ago(14_400));
    assert_eq!(r["rows"][0]["ticket"], "csv:OLD");
    let ship_row = r["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["ticket"] == "csv:SHIP")
        .unwrap()
        .clone();
    assert_eq!(ship_row["status"], "open");
    assert!(ship_row["due_at"].as_str().unwrap().len() >= 16);

    // Given to another agent: out of my rules, so the task is done with the reason. Back to me: open again.
    store
        .upsert(
            &[conv("SHIP", 30, 3, "이준호", "교환 배송비는 누가 내나요")],
            at,
        )
        .unwrap();
    call(&app, "run_tasks", json!({}));
    let mv = tasks.take();
    assert!(
        mv.iter()
            .any(|(m, a)| m == "app.move" && a["status"] == "done"),
        "{mv:?}"
    );
    let r = call(&app, "auto_tasks", json!({}));
    let row = r["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["ticket"] == "csv:SHIP")
        .unwrap()
        .clone();
    assert_eq!(
        (row["status"].as_str(), row["reason"].as_str()),
        (Some("closed"), Some("unmatched"))
    );
    store
        .upsert(
            &[conv("SHIP", 30, 2, "김하늘", "교환 배송비는 누가 내나요")],
            at,
        )
        .unwrap();
    call(&app, "run_tasks", json!({}));
    let mv = tasks.take();
    assert!(
        mv.iter()
            .any(|(m, a)| m == "app.move" && a["status"] == "todo"),
        "{mv:?}"
    );
    assert!(!mv.iter().any(|(m, _)| m == "app.capture"));

    // The app answers without a ref: the link waits, and the next pass finds the task by its key.
    *tasks.capture.lock().unwrap() = Some(Ok(json!({ "ok": true })));
    store
        .upsert(&[conv("NOREF", 20, 4, "김하늘", "배송 문의")], at)
        .unwrap();
    call(&app, "run_tasks", json!({}));
    assert_eq!(
        tasks
            .take()
            .iter()
            .filter(|(m, _)| m == "app.capture")
            .count(),
        1
    );
    let r = call(&app, "auto_tasks", json!({}));
    let row = r["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["ticket"] == "csv:NOREF")
        .unwrap()
        .clone();
    assert_eq!(row["status"], "pending");
    *tasks.capture.lock().unwrap() = None;
    *tasks.search.lock().unwrap() = json!({ "tasks": [{ "ref": "TASK-77", "title": "배송 문의", "snippet": "연결 키: cx:csv:NOREF" }] });
    call(&app, "run_tasks", json!({}));
    let next = tasks.take();
    assert!(
        next.iter()
            .any(|(m, a)| m == "app.search" && a["q"] == "cx:csv:NOREF"),
        "{next:?}"
    );
    assert!(!next.iter().any(|(m, _)| m == "app.capture"), "{next:?}");
    let r = call(&app, "auto_tasks", json!({}));
    let row = r["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["ticket"] == "csv:NOREF")
        .unwrap()
        .clone();
    assert_eq!(
        (row["ref"].as_str(), row["status"].as_str()),
        (Some("TASK-77"), Some("open"))
    );

    // A timeout: the search finds nothing yet, and no second task is made while it may still appear.
    *tasks.capture.lock().unwrap() = Some(Err("app.capture timed out".into()));
    *tasks.search.lock().unwrap() = json!({ "tasks": [] });
    store
        .upsert(&[conv("SLOW", 20, 4, "김하늘", "배송 문의 둘")], at)
        .unwrap();
    call(&app, "run_tasks", json!({}));
    *tasks.capture.lock().unwrap() = None;
    tasks.take();
    call(&app, "run_tasks", json!({}));
    let again = tasks.take();
    assert!(!again.iter().any(|(m, _)| m == "app.capture"), "{again:?}");
}

#[test]
fn grounded_words_decide_whether_a_passage_answers() {
    use crate::cx::tasks::covers;
    assert!(!covers(
        "교환 배송비는 누가 내나요",
        "사이즈 교환은 1회 무료예요. 회수 기사님이 방문해요."
    ));
    assert!(covers(
        "부분 환불 금액이 이상해요",
        "부분 환불 금액은 쿠폰 할인을 뺀 금액이에요."
    ));
    assert!(!covers("", "아무 문서"));
}

#[test]
fn a_429_inside_a_zendesk_page_keeps_the_tickets_already_read() {
    let store = store_in("zd-429");
    let creds = Creds {
        domain: "shop".into(),
        email: "cs@shop.kr".into(),
        key: "tok".into(),
        ..Default::default()
    };
    let t = |id: i64| {
        json!({ "id": id, "status": "open", "created_at": "2026-12-20T00:00:00Z", "updated_at": "2026-12-20T01:00:00Z",
        "requester_id": 1, "submitter_id": 1, "via": { "channel": "email" }, "subject": "배송 문의" })
    };
    let comments = json!({ "comments": [{ "author_id": 1, "plain_body": "배송 언제요", "created_at": "2026-12-20T00:00:00Z", "public": true }] });
    let page = json!({ "tickets": [t(1), t(2), t(3)], "users": [], "after_cursor": "C1", "end_of_stream": true });
    let http = FakeHttp::new(vec![
        ("start_time=", 200, None, page.clone()),
        ("/tickets/1/comments", 200, None, comments.clone()),
        ("/tickets/2/comments", 429, Some(30), json!({})),
    ]);
    let mut c = Connector {
        kind: "zendesk".into(),
        enabled: true,
        ..Default::default()
    };
    let run = connect::run(&store, &http, &creds, &mut c, true, 10);
    assert_eq!((run.status.as_str(), run.new_rows), ("rate_wait", 1));
    assert_eq!(c.cursor["skip"], 1);
    assert!(http.urls()[0].contains("per_page=100"));
    // The same page again from ticket 2, with the same start time: ticket 1 is not asked for again.
    c.next_at = None;
    let start = c.cursor["start"].as_i64().unwrap();
    let http = FakeHttp::new(vec![
        ("start_time=", 200, None, page),
        ("/tickets/2/comments", 200, None, comments.clone()),
        ("/tickets/3/comments", 200, None, comments),
    ]);
    let run = connect::run(&store, &http, &creds, &mut c, false, 10);
    assert_eq!((run.status.as_str(), run.new_rows), ("done", 2));
    assert!(http.urls()[0].contains(&format!("start_time={start}")));
    assert!(!http.urls().iter().any(|u| u.contains("/tickets/1/")));
    assert_eq!(store.ticket_count(), 3);
    // An open conversation from a help desk stays open whatever the quiet hours setting says.
    let open: i64 = store
        .conn()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM cx_tickets WHERE close_eff IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(open, 3);
}

#[test]
fn freshdesk_spends_at_most_its_conversation_calls_per_step() {
    let store = store_in("fd-budget");
    let creds = Creds {
        domain: "shop".into(),
        key: "k".into(),
        ..Default::default()
    };
    let n = connect::FRESHDESK_CALLS + 5;
    let list: Vec<Value> = (1..=n)
        .map(|i| json!({ "id": i, "status": 2, "source": 1, "created_at": "2026-12-20T00:00:00Z", "updated_at": "2026-12-20T01:00:00Z", "description_text": "배송 문의" }))
        .collect();
    let mut answers: Vec<(&str, u16, Option<u64>, Value)> = vec![
        ("/agents", 200, None, json!([])),
        ("/tickets?", 200, None, json!(list)),
    ];
    let paths: Vec<String> = (1..=n)
        .map(|i| format!("/tickets/{i}/conversations"))
        .collect();
    for p in &paths {
        answers.push((p.as_str(), 200, None, json!([])));
    }
    let http = FakeHttp::new(answers);
    let mut c = Connector {
        kind: "freshdesk".into(),
        enabled: true,
        ..Default::default()
    };
    let run = connect::run(&store, &http, &creds, &mut c, true, 10);
    assert_eq!(run.status, "rate_wait");
    assert_eq!(run.new_rows as usize, connect::FRESHDESK_CALLS);
    assert_eq!(
        c.cursor["skip"].as_u64().unwrap() as usize,
        connect::FRESHDESK_CALLS
    );
    assert!(
        http.urls()
            .iter()
            .any(|u| u.contains("include=stats,requester,description"))
    );
}

#[test]
fn unfinished_periods_get_no_band_and_no_comparison() {
    let s = Settings::default();
    // 84.6% shows as 85%: the band is the one for 85.
    let per = staffing(0.0, 1, 7, &s).per_agent_min;
    let at = |pct: f64| staffing(pct / 100.0 * per, 1, 7, &s);
    assert_eq!(at(84.6).band, band(85.0).0);
    assert_eq!(at(84.4).band, band(84.0).0);
    let today = "2026-12-22";
    // The week has not ended: occupancy over the days so far, no band, no needed headcount.
    let live = metrics::staffing_in(
        960.0,
        1,
        "2026-12-21",
        "2026-12-27",
        Some("2026-01-01"),
        today,
        &s,
    );
    assert_eq!(
        (
            live.partial.as_str(),
            live.days,
            live.band.as_str(),
            live.needed
        ),
        ("in_progress", 2, "", None)
    );
    // Data starts on Thursday: the week counts four days and is marked partial.
    let part = metrics::staffing_in(
        960.0,
        1,
        "2026-12-14",
        "2026-12-20",
        Some("2026-12-17"),
        today,
        &s,
    );
    assert_eq!(
        (part.partial.as_str(), part.days, part.gap),
        ("partial", 4, None)
    );
    let whole = metrics::staffing_in(
        960.0,
        1,
        "2026-12-14",
        "2026-12-20",
        Some("2026-12-01"),
        today,
        &s,
    );
    assert_eq!((whole.partial.as_str(), whole.days), ("", 7));
    assert!(!whole.band.is_empty());
    // The overview's staffing reads last week; the default period ends yesterday.
    let d = chrono::NaiveDate::from_ymd_opt(2026, 12, 22).unwrap();
    assert_eq!(
        crate::cx::analysis::last_full_week(d),
        ("2026-12-14".into(), "2026-12-20".into())
    );
    let r = crate::board::period::resolve(
        crate::board::period::default_preset("day"),
        "",
        "",
        "day",
        d,
    );
    assert_eq!(
        (r.start_ymd(), r.end_ymd()),
        ("2026-12-15".to_string(), "2026-12-21".to_string())
    );
}

#[test]
fn the_overview_marks_a_period_in_progress_and_drops_its_changes() {
    let (app, _data, _d) = setup("period-tag");
    call(
        &app,
        "import_csv",
        json!({ "text": PHONE, "source": "phone" }),
    );
    let live = call(&app, "kpis", json!({ "preset": "last7" }));
    assert_eq!(live["period_tag"], "in_progress");
    assert!(live["delta"]["inbound"].is_null());
    let s = call(&app, "summary", json!({ "preset": "this_week" }));
    assert_eq!(s["period_tag"], "in_progress");
    assert!(
        s["staffing_range"]["to"].as_str().unwrap()
            < crate::board::period::ymd(now_local().date()).as_str()
    );
    let old = call(
        &app,
        "kpis",
        json!({ "preset": "custom", "from": "2026-12-13", "to": "2026-12-14" }),
    );
    assert_eq!(old["period_tag"], "partial");
}

#[test]
fn ltv_counts_a_customer_as_gone_only_after_the_waiting_days() {
    let store = store_in("ltv-days");
    let now = now_local();
    let ago = |d: i64| crate::cx::util::fmt(now - chrono::Duration::days(d));
    let mut a = ticket("A", &ago(120), None, None, "chat", "");
    a.customer_key = "ca".into();
    let mut b = ticket("B", &ago(10), None, None, "chat", "");
    b.customer_key = "cb".into();
    store.upsert(&[(a, vec![]), (b, vec![])], now).unwrap();
    store
        .conn()
        .unwrap()
        .execute_batch(&format!(
            "INSERT INTO cx_orders (id, customer_key, at, amount, refunded) VALUES ('o1', 'ca', '{}', 30000, 0), ('o2', 'cb', '{}', 50000, 0);",
            ago(200),
            ago(40)
        ))
        .unwrap();
    let sc = Scope::period(&ago(200)[..10], &ago(0)[..10]);
    let l = crate::cx::analysis::ltv_by(
        &store.conn().unwrap(),
        &sc,
        "channel",
        90.0,
        &crate::cx::util::fmt(now),
    )
    .unwrap();
    let chat = &l["chat"];
    assert_eq!((chat.churned, chat.watching, chat.loss), (1, 1, 30000.0));
    assert_eq!(chat.days, 90.0);
}

#[test]
fn a_new_report_includes_ltv_and_staffing() {
    let mut r = crate::alert::model::Rule {
        name: "주간".into(),
        kind: "report".into(),
        check: "weekly".into(),
        ..Default::default()
    };
    r.validate().unwrap();
    assert!(r.include.contains(&"ltv".to_string()) && r.include.contains(&"staffing".to_string()));
}
