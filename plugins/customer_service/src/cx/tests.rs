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
    let mut s = Settings::default();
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
    // The 30 minutes between the answer and the close are waiting, not work: nothing until a person enters the minutes.
    assert_eq!((d.handle_min, d.cost), (None, None));
    s.handle_minutes.insert("chat".into(), 30.0);
    s.account_minutes.insert("csv:lee".into(), 12.0);
    let mut other = t.clone();
    other.end_agent = "csv:lee".into();
    assert_eq!(derive(&other, &s, now).handle_min, Some(12.0));
    let d = derive(&t, &s, now);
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
    call(
        &app,
        "save_settings",
        json!({ "settings": { "handle_minutes": { "chat": 30, "kakao": 60 } } }),
    );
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
        ("state=opened", 200, None, json!({ "userChats": [] })),
        ("state=snoozed", 200, None, json!({ "userChats": [] })),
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
    ]);
    c.next_at = None;
    let run = connect::run(&store, &http, &creds, &mut c, false, 10);
    assert_eq!(run.status, "done");
    assert_eq!(run.new_rows, 1);
    assert_eq!(c.status, "ok");
    assert_eq!(c.cursor["high"], "2026-12-20T09:10:00");
    // The next sync lists closed chats until a whole page is older, and reads only the ones that changed.
    let http = FakeHttp::new(vec![
        ("/managers", 200, None, json!({ "managers": [] })),
        (
            "state=closed",
            200,
            None,
            json!({ "userChats": [chat("d", "2026-12-21T09:00:00", "app"), chat("a", "2026-12-20T09:00:00", "app")], "next": "tok9" }),
        ),
        (
            "since=tok9",
            200,
            None,
            json!({ "userChats": [chat("c", "2026-12-19T09:00:00", "app")], "next": "tok10" }),
        ),
        ("/user-chats/d/messages", 200, None, msgs),
        ("state=opened", 200, None, json!({ "userChats": [] })),
        ("state=snoozed", 200, None, json!({ "userChats": [] })),
    ]);
    let run = connect::run(&store, &http, &creds, &mut c, false, 10);
    assert_eq!((run.status.as_str(), run.new_rows), ("done", 1));
    assert!(!http.urls().iter().any(|u| u.contains("since=tok10")));
    assert!(!http.urls().iter().any(|u| u.contains("/a/messages")));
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
    answers.push(("/agents", 200, None, json!([])));
    answers.push((
        "updated_since",
        200,
        None,
        json!([t(7, "2026-12-21T00:00:00Z")]),
    ));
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
    let restart = urls
        .iter()
        .find(|u| {
            u.contains("&page=1&") || (u.contains("updated_since") && !u.contains("page=300"))
        })
        .unwrap();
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

/// The app's task calls, answering in the shapes the app really uses.
struct FakeTasks {
    calls: Mutex<Vec<(String, Value)>>,
    refuse: Mutex<bool>,
    /// What the next captures answer. The task is still made when `kept`.
    capture: Mutex<Option<Result<Value, String>>>,
    kept: Mutex<bool>,
    /// The search index is being built.
    preparing: Mutex<bool>,
    /// Only the search index knows the tasks (another workspace).
    elsewhere: Mutex<bool>,
    items: Mutex<Vec<Value>>,
}

impl FakeTasks {
    fn new() -> Arc<Self> {
        Arc::new(FakeTasks {
            calls: Mutex::new(vec![]),
            refuse: Mutex::new(false),
            capture: Mutex::new(None),
            kept: Mutex::new(false),
            preparing: Mutex::new(false),
            elsewhere: Mutex::new(false),
            items: Mutex::new(vec![]),
        })
    }
    /// Calls that change something since the last look.
    fn take(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.calls.lock().unwrap())
            .into_iter()
            .filter(|(m, _)| ["app.capture", "app.update", "app.move"].contains(&m.as_str()))
            .collect()
    }
    fn item(&self, i: usize) -> Value {
        self.items.lock().unwrap()[i].clone()
    }
    /// A person changes a task in the app.
    fn edit(&self, i: usize, k: &str, v: Value) {
        self.items.lock().unwrap()[i][k] = v;
    }
}

impl crate::cx::app::TaskHost for FakeTasks {
    fn call(&self, method: &str, args: Value) -> Result<Value, String> {
        if *self.refuse.lock().unwrap() {
            return Err("forbidden: tasks:write".into());
        }
        self.calls
            .lock()
            .unwrap()
            .push((method.to_string(), args.clone()));
        let mut items = self.items.lock().unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        let q = args["q"].as_str().unwrap_or_default().to_string();
        let hits: Vec<Value> = items
            .iter()
            .filter(|t| t["body"].as_str().unwrap_or_default().contains(&q))
            .cloned()
            .collect();
        match method {
            "app.capture" => {
                let answer = self.capture.lock().unwrap().clone();
                let mut t = args.clone();
                t["ref"] = json!(format!("T-{}", items.len() + 1));
                t["status"] = json!("todo");
                t["done_at"] = Value::Null;
                t["updated_at"] = json!(now);
                if answer.is_none() || *self.kept.lock().unwrap() {
                    items.push(t.clone());
                }
                answer.unwrap_or(Ok(t))
            }
            "app.tasks" => {
                Ok(json!({ "items": if *self.elsewhere.lock().unwrap() { vec![] } else { hits } }))
            }
            "app.search" => {
                let rows: Vec<Value> = hits
                    .iter()
                    .map(|t| json!({ "ref": t["ref"], "title": t["title"], "snippet": "본문 앞부분", "route": "/t" }))
                    .collect();
                Ok(
                    json!({ "sections": { "tasks": rows }, "preparing": *self.preparing.lock().unwrap() }),
                )
            }
            _ => {
                let Some(t) = items.iter_mut().find(|t| t["ref"] == args["ref"]) else {
                    return Err(format!(
                        "not found: task {}",
                        args["ref"].as_str().unwrap_or_default()
                    ));
                };
                if method == "app.item" {
                    return Ok(json!({ "item": t.clone(), "refs": [], "comments": [] }));
                }
                for (k, v) in args.as_object().unwrap() {
                    t[k] = v.clone();
                }
                t["updated_at"] = json!(now);
                if method == "app.move" {
                    t["done_at"] = if args["status"] == "done" {
                        json!(now)
                    } else {
                        Value::Null
                    };
                }
                Ok(t.clone())
            }
        }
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
    // The rules 0.2.0 came with, sent to the app: my open conversation, and the angry one nobody answers.
    call(
        &app,
        "save_task_rules",
        json!({ "rules": [{ "id": "mine", "mine": true, "to_app": true },
            { "id": "angry", "unassigned": true, "angry": "yes", "priority": "urgent", "due_hours": 4, "to_app": true }] }),
    );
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
    assert_eq!(view["default"], false);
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
        json!({ "rules": [{ "name": "카카오", "channels": ["kakao"], "priority": "high", "due_hours": 24, "project": "CS", "to_app": true }] }),
    );
    let mut e = open("E", "", "kakao");
    e.0.created_at = ago(50);
    e.1[0].at = ago(50);
    store.upsert(&[e, open("F", "", "chat")], at).unwrap();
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
    call(
        &app,
        "save_task_rules",
        json!({ "rules": [{ "id": "angry", "angry": "yes", "to_app": true }] }),
    );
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
    // The plugin's own list has it all the same.
    assert_eq!(r["open"], 1);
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

    call(
        &app,
        "save_task_rules",
        json!({ "rules": [{ "id": "mine", "mine": true, "priority": "urgent", "due_hours": 4, "to_app": true }] }),
    );
    // A conversation from two days ago that moved five minutes ago is picked up.
    // The draft rests on the refund passage only when the question is about it.
    store
        .upsert(
            &[
                conv(
                    "OLD",
                    2_880,
                    5,
                    "김하늘",
                    "부분 환불 금액이 이상해요. 010-1234-5678 로 연락 주세요",
                ),
                conv("SHIP", 30, 5, "김하늘", "교환 배송비는 누가 내나요"),
            ],
            at,
        )
        .unwrap();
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
    assert_eq!(old["at"], ago(2_880));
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
    let row_of = |id: &str| {
        call(&app, "auto_tasks", json!({}))["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["ticket"] == id)
            .unwrap()
            .clone()
    };
    let captures =
        |list: Vec<(String, Value)>| list.iter().filter(|c| c.0 == "app.capture").count();
    *tasks.capture.lock().unwrap() = Some(Ok(json!({ "ok": true })));
    *tasks.kept.lock().unwrap() = true;
    store
        .upsert(&[conv("NOREF", 20, 4, "김하늘", "배송 문의")], at)
        .unwrap();
    call(&app, "run_tasks", json!({}));
    assert_eq!(captures(tasks.take()), 1);
    assert_eq!(row_of("csv:NOREF")["status"], "pending");
    *tasks.capture.lock().unwrap() = None;
    call(&app, "run_tasks", json!({}));
    assert_eq!(captures(tasks.take()), 0);
    let row = row_of("csv:NOREF");
    assert_eq!(
        (row["ref"].as_str(), row["status"].as_str()),
        (Some("T-3"), Some("open"))
    );

    // A timeout whose task was made in another workspace: only the search knows it, and the snippet does not hold the key.
    *tasks.capture.lock().unwrap() = Some(Err("app.capture timed out".into()));
    *tasks.elsewhere.lock().unwrap() = true;
    store
        .upsert(&[conv("SLOW", 20, 4, "김하늘", "배송 문의 둘")], at)
        .unwrap();
    call(&app, "run_tasks", json!({}));
    tasks.take();
    *tasks.capture.lock().unwrap() = None;
    call(&app, "run_tasks", json!({}));
    assert_eq!(captures(tasks.take()), 0);
    assert_eq!(row_of("csv:SLOW")["ref"], "T-4");

    // A timeout that made nothing: asked again only once ten minutes passed and the search index is complete.
    *tasks.capture.lock().unwrap() = Some(Err("app.capture timed out".into()));
    *tasks.kept.lock().unwrap() = false;
    // `SLO` is the start of another key: that task is not this one.
    store
        .upsert(&[conv("SLO", 20, 4, "김하늘", "배송 문의 셋")], at)
        .unwrap();
    call(&app, "run_tasks", json!({}));
    *tasks.capture.lock().unwrap() = None;
    tasks.take();
    call(&app, "run_tasks", json!({}));
    assert_eq!(captures(tasks.take()), 0);
    assert_eq!(row_of("csv:SLO")["status"], "pending");
    let conn = store.conn().unwrap();
    conn.execute(
        "UPDATE cx_task_links SET pending_at = ? WHERE ticket = 'csv:SLO'",
        [ago(11)],
    )
    .unwrap();
    *tasks.preparing.lock().unwrap() = true;
    call(&app, "run_tasks", json!({}));
    assert_eq!(captures(tasks.take()), 0);
    *tasks.preparing.lock().unwrap() = false;
    call(&app, "run_tasks", json!({}));
    assert_eq!(captures(tasks.take()), 1);
    assert_eq!(row_of("csv:SLO")["ref"], "T-5");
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

// ---------- 0.3.0: the plugin's own to-do list ----------

struct Desk {
    app: Arc<App>,
    store: crate::cx::store::Store,
    tasks: Arc<FakeTasks>,
    now: chrono::NaiveDateTime,
}

/// Minutes before now.
fn ago(m: i64) -> String {
    crate::cx::util::fmt(now_local() - chrono::Duration::minutes(m))
}

impl Desk {
    fn new(name: &str) -> Desk {
        let (app, _data, _d) = setup(name);
        let tasks = FakeTasks::new();
        app.set_task_host(tasks.clone());
        let store = app.store();
        Desk {
            app,
            store,
            tasks,
            now: now_local(),
        }
    }
    /// Minutes before one fixed time, so the same message keeps its time when it is written again.
    fn ago(&self, m: i64) -> String {
        crate::cx::util::fmt(self.now - chrono::Duration::minutes(m))
    }
    /// A conversation of a help desk: `(who, minutes ago, text)`.
    fn put(&self, id: &str, msgs: &[(&str, i64, &str)], closed: bool) {
        let first = msgs.iter().find(|m| m.0 == "agent").map(|m| self.ago(m.1));
        let mut t = ticket(id, &self.ago(msgs[0].1), first.as_deref(), None, "chat", "");
        t.source = "channeltalk".into();
        t.first_speaker = msgs[0].0.into();
        t.last_message_at = msgs.last().map(|m| self.ago(m.1));
        t.updated_at = self.ago(msgs.last().unwrap().1 - closed as i64);
        t.closed_at = closed.then(|| self.ago(0));
        let list: Vec<Message> = msgs
            .iter()
            .map(|(who, m, text)| Message {
                at: self.ago(*m),
                sender: who.to_string(),
                account: String::new(),
                text: text.to_string(),
            })
            .collect();
        t.body = crate::cx::connect::channeltalk::body_of(&list);
        self.store.upsert(&[(t, list)], now_local()).unwrap();
    }
    fn run(&self) {
        call(&self.app, "run_tasks", json!({}));
    }
    fn task(&self, id: &str) -> Value {
        call(
            &self.app,
            "task",
            json!({ "ticket": format!("channeltalk:{id}") }),
        )
    }
    fn act(&self, id: &str, action: &str) -> Value {
        call(
            &self.app,
            "task_action",
            json!({ "ticket": format!("channeltalk:{id}"), "action": action }),
        )
    }
    fn counts(&self) -> (i64, i64, i64) {
        let c = call(&self.app, "inbox", json!({}))["counts"].clone();
        (
            c["reply"].as_i64().unwrap(),
            c["wait"].as_i64().unwrap(),
            c["done"].as_i64().unwrap(),
        )
    }
}

#[test]
fn every_open_conversation_is_a_task_without_the_app_or_an_account() {
    let d = Desk::new("inbox");
    d.put(
        "NEW",
        &[("customer", 10, "안녕하세요\n배송 언제 와요?")],
        false,
    );
    d.put("PHOTO", &[("customer", 5, "")], false);
    d.put("OLD", &[("customer", 60 * 24 * 20, "오래된 문의")], false);
    d.put(
        "ANSWERED",
        &[("customer", 50, "교환 되나요"), ("agent", 40, "네 됩니다")],
        false,
    );
    d.put("ENDED", &[("customer", 50, "끝난 문의")], true);
    d.put("OURS", &[("agent", 50, "이벤트 안내예요")], false);
    d.run();
    assert_eq!(d.counts(), (3, 1, 0));
    assert!(d.tasks.calls.lock().unwrap().is_empty());
    let t = d.task("NEW");
    assert_eq!(t["title"], "배송 언제 와요?");
    assert_eq!(t["state"], "reply");
    assert_eq!(t["type"], "");
    assert!(!d.task("PHOTO")["title"].as_str().unwrap().is_empty());
    // Waited half an hour: more urgent than a new one.
    assert_eq!(d.task("OLD")["priority"], "high");
    let rows = call(&d.app, "inbox", json!({ "state": "reply" }))["rows"].clone();
    assert_eq!(rows[0]["ticket"], "channeltalk:OLD");
    // The customer answers our message: now it is one.
    d.put(
        "OURS",
        &[
            ("agent", 50, "이벤트 안내예요"),
            ("customer", 1, "참여할게요"),
        ],
        false,
    );
    d.run();
    assert_eq!(d.counts(), (4, 1, 0));
}

#[test]
fn a_new_customer_message_reopens_a_finished_task() {
    let d = Desk::new("again");
    let first = ("customer", 50, "교환 되나요");
    let answer = ("agent", 40, "네 됩니다");
    d.put("A", &[first, answer], false);
    d.run();
    call(
        &d.app,
        "save_task",
        json!({ "ticket": "channeltalk:A", "memo": "창고 확인함\n둘째 줄" }),
    );
    assert_eq!(d.act("A", "done")["state"], "done");
    d.run();
    assert_eq!(d.counts(), (0, 0, 1), "stays finished");
    // Finishing it left the conversation open.
    let open: bool = d
        .store
        .conn()
        .unwrap()
        .query_row(
            "SELECT close_eff IS NULL FROM cx_tickets WHERE id = 'channeltalk:A'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(open);
    // An agent's message is not a reason, a customer's is.
    d.put("A", &[first, answer, ("agent", 30, "더 있으세요?")], false);
    d.run();
    assert_eq!(d.counts(), (0, 0, 1));
    d.put(
        "A",
        &[
            first,
            answer,
            ("agent", 30, "더 있으세요?"),
            ("customer", 2, "색상도요"),
        ],
        false,
    );
    d.run();
    let t = d.task("A");
    assert_eq!(
        (t["state"].as_str(), t["again"].as_bool()),
        (Some("reply"), Some(true))
    );
    assert_eq!(t["memo"], "창고 확인함\n둘째 줄");
    // The help desk ends it, then opens it again.
    d.put("A", &[first, answer, ("customer", 2, "색상도요")], true);
    d.run();
    assert_eq!(d.task("A")["done_by"], "source");
    // A person opens it although the conversation ended: it stays until they finish it.
    d.act("A", "reopen");
    d.run();
    assert_eq!(d.task("A")["state"], "reply");
}

#[test]
fn drafts_follow_the_newest_question_and_keep_what_a_person_wrote() {
    let d = Desk::new("drafts");
    d.app.set_docs_hook(Arc::new(|_q: &str| {
        vec![
            json!({ "source": "FAQ.md", "loc": "환불", "text": "부분 환불 금액은 쿠폰 할인을 뺀 금액이에요." }),
            json!({ "source": "FAQ.md", "loc": "반품", "text": "반품 접수는 마이페이지에서 해요." }),
        ]
    }));
    let many = "안녕하세요\n지난주에 니트 두 벌을 주문했어요\n그중 하나가 마음에 안 들어요\n부분 환불 금액은 어떻게 되나요?\n감사합니다";
    d.put("A", &[("customer", 20, many)], false);
    d.run();
    let t = d.task("A");
    assert!(t["draft"]["text"].as_str().unwrap().contains("쿠폰"), "{t}");
    assert!(t["draft"]["basis"].as_str().unwrap().contains("FAQ.md"));
    // A newer question gets a new draft.
    let one = ("customer", 20, many);
    let ans = ("agent", 15, "안내드렸어요");
    d.put(
        "A",
        &[one, ans, ("customer", 10, "반품 접수는 어디서 하나요?")],
        false,
    );
    d.run();
    let text = d.task("A")["draft"]["text"].as_str().unwrap().to_string();
    assert!(text.contains("마이페이지"), "{text}");
    // Nothing to rest on: no draft, not the old one.
    d.put(
        "A",
        &[
            one,
            ans,
            ("agent", 9, "네"),
            ("customer", 8, "교환 배송비는 누가 내나요"),
        ],
        false,
    );
    d.run();
    assert_eq!(d.task("A")["draft"]["text"], "");
    // A person's text stays when the customer writes again.
    call(
        &d.app,
        "save_task",
        json!({ "ticket": "channeltalk:A", "draft": "제가 쓴 답" }),
    );
    d.put(
        "A",
        &[
            one,
            ans,
            ("agent", 9, "네"),
            ("customer", 3, "반품 접수는 어디서 하나요?"),
        ],
        false,
    );
    d.run();
    let t = d.task("A");
    assert_eq!(t["draft"]["text"], "제가 쓴 답");
    assert_eq!(t["draft"]["old"], true);
    // Asked for: a new one takes its place.
    assert!(
        d.act("A", "draft")["draft"]["text"]
            .as_str()
            .unwrap()
            .contains("마이페이지")
    );
}

#[test]
fn the_app_task_and_the_plugin_task_follow_each_other() {
    let d = Desk::new("app-sync");
    let q = ("customer", 50, "교환 되나요");
    let a = ("agent", 40, "네 됩니다");
    d.put("A", &[q, a], false);
    d.run();
    assert!(d.tasks.take().is_empty());
    assert_eq!(d.act("A", "send")["app"], "made");
    assert_eq!(d.tasks.take().len(), 1);
    // A person adds to the body and changes the priority there: neither is lost.
    let body = d.tasks.item(0)["body"].as_str().unwrap().to_string();
    d.tasks.edit(
        0,
        "body",
        json!(format!("팀장님 확인 필요\n{body}\n- 전화함")),
    );
    d.tasks.edit(0, "priority_level", json!("low"));
    call(
        &d.app,
        "fix_ai",
        json!({ "id": "channeltalk:A", "field": "angry", "value": true }),
    );
    d.run();
    let item = d.tasks.item(0);
    let text = item["body"].as_str().unwrap();
    assert!(
        text.starts_with("팀장님 확인 필요\n") && text.ends_with("\n- 전화함"),
        "{text}"
    );
    assert_eq!(text.matches("cx:channeltalk:A").count(), 1);
    assert_eq!(item["priority_level"], "low");
    d.tasks.take();
    d.run();
    assert!(d.tasks.take().is_empty(), "nothing left to send");
    // Finished in the app: finished here. A new customer message opens both.
    d.tasks.edit(0, "status", json!("done"));
    d.tasks
        .edit(0, "done_at", json!(chrono::Utc::now().to_rfc3339()));
    d.run();
    let t = d.task("A");
    assert_eq!(
        (t["state"].as_str(), t["done_by"].as_str()),
        (Some("done"), Some("app"))
    );
    d.run();
    assert_eq!(d.task("A")["state"], "done");
    d.put("A", &[q, a, ("customer", -1, "하나 더요")], false);
    d.run();
    assert_eq!(d.task("A")["state"], "reply");
    assert_eq!(d.tasks.item(0)["status"], "todo");
    // Finished here: moved there.
    d.act("A", "done");
    assert_eq!(d.tasks.item(0)["status"], "done");
    d.act("A", "reopen");
    assert_eq!(d.tasks.item(0)["status"], "todo");
    // Deleted there: finished here, and not made again by itself.
    d.tasks.items.lock().unwrap().clear();
    d.run();
    let t = d.task("A");
    assert_eq!(
        (t["state"].as_str(), t["app"].as_str()),
        (Some("done"), Some(""))
    );
    d.put("A", &[q, a, ("customer", -2, "여보세요?")], false);
    d.tasks.take();
    d.run();
    assert_eq!(d.task("A")["state"], "reply");
    assert!(d.tasks.take().is_empty());
}

/// A model that fails on conversations holding a word, or altogether.
struct Shaky {
    down: Mutex<bool>,
    asked: Mutex<usize>,
}
impl Model for Shaky {
    fn json(&self, system: &str, input: &Value, schema: &Value) -> Result<Value, String> {
        *self.asked.lock().unwrap() += 1;
        if *self.down.lock().unwrap() || input.to_string().contains("고장") {
            return Err("error.model".into());
        }
        FakeModel.json(system, input, schema)
    }
}

#[test]
fn a_failing_model_stops_neither_the_tasks_nor_the_other_conversations() {
    let name = "shaky";
    let d = dir(name);
    let host = json!({ "host": { "dir": env!("CARGO_MANIFEST_DIR"), "data_dir": d, "db_path": d.join("customer_service.sqlite"), "lang": "ko", "config": { "model": "auto" } } });
    let model = Arc::new(Shaky {
        down: Mutex::new(true),
        asked: Mutex::new(0),
    });
    let app = Arc::new(App::with_fakes(
        crate::link::Link::alone("cx"),
        Some(model.clone()),
        None,
        HashMap::new(),
    ));
    app.handle("activate", &host).unwrap();
    let tasks = FakeTasks::new();
    app.set_task_host(tasks.clone());
    let desk = Desk {
        store: app.store(),
        app,
        tasks,
        now: now_local(),
    };
    call(
        &desk.app,
        "save_types",
        json!({ "q_type": ["배송 지연", "환불 요청"], "service_type": [], "customer_type": [] }),
    );
    for i in 0..12 {
        desk.put(
            &format!("N{i}"),
            &[("customer", 60 + i, "배송 문의")],
            false,
        );
    }
    desk.put("BAD", &[("customer", 5, "고장 문의")], false);
    desk.run();
    assert_eq!(desk.counts().0, 13);
    // Down: one group, three alone, then it stops and says so.
    *model.asked.lock().unwrap() = 0;
    call_err(&desk.app, "classify", json!({}));
    assert_eq!(*model.asked.lock().unwrap(), 4);
    let ai = call(&desk.app, "inbox", json!({}))["ai"].clone();
    assert_eq!(ai["error"], "error.model");
    assert!(ai["next_at"].is_string());
    // Back: everything but the bad one, which is given up on after a few tries.
    *model.down.lock().unwrap() = false;
    for _ in 0..4 {
        call(&desk.app, "retry_ai", json!({}));
    }
    for _ in 0..4 {
        call(&desk.app, "classify", json!({}));
    }
    let ai = call(&desk.app, "inbox", json!({}))["ai"].clone();
    assert_eq!(ai["done"], 12, "{ai}");
    assert_eq!(ai["failed"], 1);
    assert_eq!(desk.task("BAD")["ai_failed"], true);
    let before = *model.asked.lock().unwrap();
    call(&desk.app, "classify", json!({}));
    assert_eq!(*model.asked.lock().unwrap(), before, "left alone");
    // The customer writes something else: read again.
    desk.put(
        "BAD",
        &[("customer", 5, "환불 문의"), ("customer", 1, "환불이요")],
        false,
    );
    call(&desk.app, "classify", json!({}));
    assert_eq!(desk.task("BAD")["type"], "환불 요청");
}

#[test]
fn a_type_list_change_asks_again_only_where_it_matters() {
    let d = Desk::new("types");
    let list = |q: Value| json!({ "q_type": q, "service_type": ["배송"], "customer_type": [] });
    call(
        &d.app,
        "save_types",
        list(json!(["배송 지연", "환불 요청"])),
    );
    d.put("A", &[("customer", 9, "환불 문의")], false);
    d.put("B", &[("customer", 8, "배송 문의")], false);
    call(&d.app, "classify", json!({}));
    let left = || d.store.unclassified(50).len();
    assert_eq!(left(), 0);
    call(
        &d.app,
        "save_types",
        list(json!(["배송 지연", "환불 요청", "교환"])),
    );
    assert_eq!(left(), 0, "a longer list leaves what has a type");
    call(&d.app, "save_types", list(json!(["배송 지연", "교환"])));
    assert_eq!(left(), 1, "its type is gone");
}

#[test]
fn rules_and_data_of_0_2_0_come_along() {
    let d = dir("upgrade");
    let db = d.join("customer_service.sqlite");
    {
        let c = crate::db::open_at(&db, 3);
        c.execute_batch(
            "INSERT INTO cx_tickets (id, source, ext_id, channel, created_at, updated_at, handle_min, cost, work_min, body, customer_key, first_response_at) VALUES
 ('channeltalk:a', 'channeltalk', 'a', 'chat', '2026-12-20T09:00:00', '2026-12-21T09:00:00', 90, 5, NULL, 'customer: x', '', '2026-12-20T09:05:00'),
 ('channeltalk:b', 'channeltalk', 'b', 'chat', '2026-12-20T09:00:00', '2026-12-21T09:00:00', NULL, NULL, NULL, 'customer: x', '', NULL),
 ('phone:c', 'phone', 'c', 'phone', '2026-12-20T09:00:00', '2026-12-20T09:00:00', 5, 3, 5, '', '', '2026-12-20T09:00:00');
INSERT INTO cx_messages (ticket, seq, at, sender, account, text) VALUES ('channeltalk:a', 0, '2026-12-20T09:00:00', 'customer', '', '배송 문의'), ('channeltalk:b', 0, '2026-12-20T09:00:00', 'customer', '', '교환 문의');
INSERT INTO cx_task_links (ticket, rule, task_ref, title, sent, closed, created_at, updated_at) VALUES
 ('channeltalk:a', 'mine', 'T-1', '배송 문의', '{\"title\":\"x\"}', 0, '2026-12-20T09:01:00', '2026-12-20T09:01:00');",
        )
        .unwrap();
        c.execute(
            "INSERT INTO kv (key, value) VALUES ('cx.task_rules', ?1)",
            [json!([{ "id": "mine", "mine": true, "enabled": true }, { "id": "r9", "name": "카카오", "channels": ["kakao"], "enabled": true }]).to_string()],
        )
        .unwrap();
    }
    let host = json!({ "host": { "dir": env!("CARGO_MANIFEST_DIR"), "data_dir": d, "db_path": db, "lang": "ko", "config": { "model": "auto" } } });
    let app = Arc::new(App::with_fakes(
        crate::link::Link::alone("cx"),
        Some(Arc::new(FakeModel)),
        None,
        HashMap::new(),
    ));
    app.handle("activate", &host).unwrap();
    let tasks = FakeTasks::new();
    tasks.items.lock().unwrap().push(json!({ "ref": "T-1", "title": "x", "body": "사람이 쓴 글", "status": "todo", "priority_level": "medium" }));
    app.set_task_host(tasks.clone());
    let rules = call(&app, "task_rules", json!({}))["rules"].clone();
    let to_app: Vec<(String, bool)> = rules
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["rule"]["id"].as_str().unwrap().into(),
                r["rule"]["to_app"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        to_app,
        [
            ("mine".into(), false),
            ("r9".into(), true),
            ("open".into(), false)
        ]
    );
    call(&app, "run_tasks", json!({}));
    let inbox = call(&app, "inbox", json!({}));
    assert_eq!(inbox["counts"]["reply"], 2, "{inbox}");
    // The task 0.2.0 made is the same one, and only it is in the app.
    assert!(!tasks.take().iter().any(|(m, _)| m == "app.capture"));
    assert_eq!(
        call(&app, "task", json!({ "ticket": "channeltalk:a" }))["ref"],
        "T-1"
    );
    assert_eq!(tasks.item(0)["body"], "사람이 쓴 글");
    let conn = app.store().conn().unwrap();
    let minutes: Vec<Option<f64>> = conn
        .prepare("SELECT handle_min FROM cx_tickets ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(minutes, [None, None, Some(5.0)]);
}

/// Channel Talk lists built from chats as they are now, in either order.
struct FakeChannel {
    chats: Mutex<Vec<Value>>,
    messages: Mutex<HashMap<String, Vec<Value>>>,
    by: &'static str,
    seen: Mutex<Vec<String>>,
}
impl Http for FakeChannel {
    fn get(&self, url: &str, _: &[(String, String)]) -> Result<Resp, String> {
        self.seen.lock().unwrap().push(url.to_string());
        let ok = |v: Value| {
            Ok(Resp {
                status: 200,
                retry_after: None,
                body: v.to_string(),
            })
        };
        let q = |k: &str| {
            url.split(['?', '&'])
                .find_map(|p| p.strip_prefix(&format!("{k}=")))
                .map(String::from)
        };
        if url.contains("/managers") {
            return ok(json!({ "managers": [] }));
        }
        let path = url.split('?').next().unwrap();
        let limit: usize = q("limit").and_then(|x| x.parse().ok()).unwrap_or(25);
        if let Some(id) = path.strip_suffix("/messages") {
            let id = id.rsplit('/').next().unwrap();
            let mut l = self.messages.lock().unwrap()[id].clone();
            if q("sortOrder").as_deref() == Some("desc") {
                l.reverse();
            }
            l.truncate(limit);
            return ok(json!({ "messages": l }));
        }
        let mut chats = self.chats.lock().unwrap().clone();
        if !path.ends_with("/user-chats") {
            let id = path.rsplit('/').next().unwrap();
            return match chats.iter().find(|c| c["id"] == id) {
                Some(c) => ok(json!({ "userChat": c })),
                None => Ok(Resp {
                    status: 404,
                    retry_after: None,
                    body: "{}".into(),
                }),
            };
        }
        chats.retain(|c| c["state"].as_str() == q("state").as_deref());
        chats.sort_by_key(|c| -c[self.by].as_i64().unwrap());
        let from: usize = q("since").and_then(|x| x.parse().ok()).unwrap_or(0);
        let next = (from + limit < chats.len()).then(|| (from + limit).to_string());
        let page: Vec<Value> = chats.into_iter().skip(from).take(limit).collect();
        ok(json!({ "userChats": page, "next": next }))
    }
}

#[test]
fn channel_talk_misses_nothing_in_either_list_order() {
    for by in ["createdAt", "updatedAt"] {
        let store = store_in(&format!("ct-{by}"));
        let t = |m: i64| ms(&ago(m));
        let chat = |id: &str, state: &str, made: i64, changed: i64| {
            json!({ "id": id, "channelId": "77", "userId": "u", "state": state, "createdAt": t(made), "updatedAt": t(changed),
                "closedAt": if state == "closed" { json!(t(changed)) } else { Value::Null } })
        };
        let msg = |id: &str, who: &str, m: i64, text: &str| json!({ "id": id, "personType": who, "personId": "m1", "createdAt": t(m), "plainText": text });
        let http = FakeChannel {
            chats: Mutex::new(vec![]),
            messages: Mutex::new(HashMap::new()),
            by,
            seen: Mutex::new(vec![]),
        };
        // 150 open chats: the oldest is on the second page.
        for i in 0..150 {
            let id = format!("o{i}");
            http.chats
                .lock()
                .unwrap()
                .push(chat(&id, "opened", 5000 + i, 5000 + i));
            http.messages
                .lock()
                .unwrap()
                .insert(id, vec![msg("1", "user", 5000 + i, "문의")]);
        }
        let mut note = msg("2", "manager", 4900, "내부 메모예요");
        note["options"] = json!(["private"]);
        http.messages
            .lock()
            .unwrap()
            .get_mut("o0")
            .unwrap()
            .push(note);
        http.messages.lock().unwrap().insert(
            "o1".into(),
            (0..450)
                .map(|i| msg(&i.to_string(), "user", 5001 - i, &format!("글 {i}")))
                .collect(),
        );
        let creds = Creds {
            key: "k".into(),
            secret: "s".into(),
            ..Default::default()
        };
        let mut c = Connector {
            kind: "channeltalk".into(),
            enabled: true,
            ..Default::default()
        };
        let run = connect::run(&store, &http, &creds, &mut c, true, 50);
        assert_eq!((run.status.as_str(), run.new_rows), ("done", 150), "{by}");
        assert_eq!(store.messages("channeltalk:o0").len(), 1, "no private note");
        let long = store.messages("channeltalk:o1");
        assert_eq!(long.len(), 220);
        assert_eq!(
            (long[0].1.text.as_str(), long[219].1.text.as_str()),
            ("글 0", "글 449")
        );
        assert!(store.updated_at("channeltalk:o0").is_some());

        // Nothing changed: no chat is read.
        http.seen.lock().unwrap().clear();
        connect::run(&store, &http, &creds, &mut c, false, 50);
        assert!(
            !http
                .seen
                .lock()
                .unwrap()
                .iter()
                .any(|u| u.contains("/messages")),
            "{by}"
        );

        // Times are kept to the second: put the last scan clearly before the next one.
        store
            .conn()
            .unwrap()
            .execute("UPDATE cx_tickets SET seen_at = ?", [ago(5)])
            .unwrap();
        // The oldest open chat gets a message, another one closes, a third disappears, and one came and went.
        {
            let mut l = http.chats.lock().unwrap();
            l[149] = chat("o149", "opened", 5149, 1);
            l[148] = chat("o148", "closed", 5148, 1);
            l.remove(147);
            l.push(chat("quick", "closed", 3, 2));
            let mut m = http.messages.lock().unwrap();
            m.get_mut("o149")
                .unwrap()
                .push(msg("9", "user", 1, "답이 없네요"));
            m.insert("quick".into(), vec![msg("1", "user", 3, "해결됐어요")]);
        }
        let run = connect::run(&store, &http, &creds, &mut c, false, 50);
        assert_eq!(
            (run.status.as_str(), run.new_rows, run.updated_rows),
            ("done", 1, 2),
            "{by}"
        );
        assert_eq!(store.messages("channeltalk:o149").len(), 2);
        let open: i64 = store
            .conn()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM cx_tickets WHERE close_eff IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(open, 148, "{by}");
        let url: String = store
            .conn()
            .unwrap()
            .query_row(
                "SELECT url FROM cx_tickets WHERE id = 'channeltalk:quick'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            url,
            "https://desk.channel.io/#/channels/77/user_chats/quick"
        );
    }
}

#[test]
fn staffing_waits_for_the_minutes_and_risk_words_come_from_the_messages() {
    let d = Desk::new("minutes");
    d.put(
        "A",
        &[
            ("customer", 200, "소비자원에 신고할게요"),
            ("agent", 190, "죄송합니다"),
        ],
        true,
    );
    let st = |d: &Desk| {
        call(&d.app, "staffing", json!({}))["periods"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["staffing"]
            .clone()
    };
    let s = st(&d);
    assert_eq!(s["needs_input"], json!(["chat"]), "{s}");
    assert!(s["occupancy"].is_null() && s["needed"].is_null(), "{s}");
    call(
        &d.app,
        "save_settings",
        json!({ "settings": { "handle_minutes": { "chat": 12 } } }),
    );
    assert_eq!(st(&d)["needs_input"], json!([]));
    // The model gave no keywords at all.
    let today = now_local().format("%Y-%m-%d").to_string();
    let from = (now_local() - chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();
    let k = call(
        &d.app,
        "keywords",
        json!({ "preset": "custom", "from": from, "to": today }),
    );
    let row = k["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["keyword"] == "소비자원")
        .cloned();
    assert_eq!(
        row.as_ref().map(|r| (r["cur"].clone(), r["risk"].clone())),
        Some((json!(1), json!(true))),
        "{k}"
    );
}

#[test]
fn small_rules_of_the_list() {
    use crate::cx::tasks::{answers, has_key, headline, is_greeting};
    assert!(
        is_greeting("안녕하세요!")
            && is_greeting("Hi there,")
            && is_greeting("안녕하세요 문의드립니다")
    );
    assert!(!is_greeting("shipping?") && !is_greeting("안녕하세요 배송 언제 와요"));
    assert_eq!(
        headline("안녕하세요\n\n반품하고 싶어요"),
        Some("반품하고 싶어요")
    );
    assert_eq!(
        headline("안녕하세요\n지난주에 니트를 주문했는데요\n교환 되나요?"),
        Some("교환 되나요?")
    );
    // Anger and "when will you answer?" are not what it is about.
    assert_eq!(
        headline("밑창이 떨어졌어요\n진짜 최악이네요 화가 나요\n답변 주세요?"),
        Some("밑창이 떨어졌어요")
    );
    assert!(has_key("연결 키: cx:a:1\n끝", "cx:a:1") && !has_key("cx:a:12", "cx:a:1"));
    assert!(!answers(
        "니트를 샀어요. 교환 배송비는 누가 내나요",
        "사이즈 교환은 1회 무료예요."
    ));
    let m = crate::cx::util::mask_text;
    assert!(m("010-1234-5678").contains("****"));
    assert_eq!(m("주문 202612201234"), "주문 202612201234");
    let c = Connector {
        enabled: true,
        synced_at: Some(ago(6)),
        ..Default::default()
    };
    assert!(connect::due(&c, now_local()));
    let d = Desk::new("zendesk-new");
    assert_eq!(
        call_err(
            &d.app,
            "save_connector",
            json!({ "kind": "zendesk", "domain": "shop", "enabled": true })
        ),
        "error.not_ready"
    );
}

// ---------- which tasks the app gets, and what is hidden in them ----------

const TWO_AGENTS: &str = "INSERT INTO cx_people (id, pos, name) VALUES ('me', 1, '나'), ('col', 2, '동료');
INSERT INTO cx_accounts (id, source, ext_id, name, person, kind) VALUES ('ct:me', 'channeltalk', 'me', '나', 'me', 'agent'), ('ct:col', 'channeltalk', 'col', '동료', 'col', 'agent');
INSERT INTO kv (key, value) VALUES ('cx.me', '\"me\"');";

/// A 0.2.0 database, started by this release.
fn upgraded(name: &str, sql: &str, rules: Value) -> Desk {
    let d = dir(name);
    let db = d.join("customer_service.sqlite");
    {
        let c = crate::db::open_at(&db, 3);
        c.execute_batch(sql).unwrap();
        if !rules.is_null() {
            c.execute(
                "INSERT INTO kv (key, value) VALUES ('cx.task_rules', ?1)",
                [rules.to_string()],
            )
            .unwrap();
        }
    }
    let host = json!({ "host": { "dir": env!("CARGO_MANIFEST_DIR"), "data_dir": d, "db_path": db, "lang": "ko", "config": { "model": "auto" } } });
    let app = Arc::new(App::with_fakes(
        crate::link::Link::alone("cx"),
        Some(Arc::new(FakeModel)),
        None,
        HashMap::new(),
    ));
    app.handle("activate", &host).unwrap();
    let tasks = FakeTasks::new();
    app.set_task_host(tasks.clone());
    let store = app.store();
    Desk {
        app,
        store,
        tasks,
        now: now_local(),
    }
}

fn old_ticket(id: &str, minutes: i64, agent: &str) -> String {
    let at = ago(minutes);
    format!(
        "INSERT INTO cx_tickets (id, source, ext_id, channel, created_at, updated_at, body, customer_key, agent_account, end_agent, inbound) VALUES ('channeltalk:{id}', 'channeltalk', '{id}', 'chat', '{at}', '{at}', 'customer: x', '', '{agent}', '{agent}', 1);
INSERT INTO cx_messages (ticket, seq, at, sender, account, text) VALUES ('channeltalk:{id}', 0, '{at}', 'customer', '', '문의 {id}');\n"
    )
}

fn old_link(id: &str, task: &str, rule: &str, reason: &str) -> String {
    let (at, closed) = (ago(1440), !reason.is_empty() as i64);
    format!(
        "INSERT INTO cx_task_links (ticket, rule, task_ref, title, sent, closed, reason, created_at, updated_at) VALUES ('channeltalk:{id}', '{rule}', '{task}', 't', '{{}}', {closed}, '{reason}', '{at}', '{at}');\n"
    )
}

impl Desk {
    fn captures(&self) -> usize {
        self.tasks
            .take()
            .iter()
            .filter(|(m, _)| m == "app.capture")
            .count()
    }
    fn assign(&self, id: &str, account: &str) {
        self.store
            .conn()
            .unwrap()
            .execute(
                "UPDATE cx_tickets SET agent_account = ?1, end_agent = ?1 WHERE ext_id = ?2",
                [account, id],
            )
            .unwrap();
        self.run();
    }
    /// Turns the app switch of one rule.
    fn to_app(&self, id: &str, on: bool) {
        let mut rules: Vec<Value> = call(&self.app, "task_rules", json!({}))["rules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["rule"].clone())
            .collect();
        for r in rules.iter_mut().filter(|r| r["id"] == id) {
            r["to_app"] = json!(on);
        }
        call(&self.app, "save_task_rules", json!({ "rules": rules }));
    }
    fn there(&self, i: usize) -> String {
        self.tasks.item(i)["status"].as_str().unwrap().to_string()
    }
}

#[test]
fn an_update_sends_no_older_conversation_to_the_app() {
    let mut sql = String::new();
    for i in 0..60 {
        sql += &old_ticket(&format!("old{i}"), 60 * 100 + i, "");
    }
    sql += &old_ticket("recent", 30, "");
    let d = upgraded(
        "up-flood",
        &sql,
        json!([{ "id": "r9", "name": "전체", "enabled": true, "priority": "medium" }]),
    );
    d.run();
    d.run();
    assert_eq!(d.captures(), 0);
    assert_eq!(d.counts(), (61, 0, 0));
    // One the old release never collected, open for days: here, not in the app.
    d.put("missed", &[("customer", 60 * 90, "못 가져온 문의")], false);
    d.run();
    assert_eq!(d.captures(), 0);
    // New since the update, and an older one whose customer writes again.
    d.put("new", &[("customer", 5, "새 문의")], false);
    d.put(
        "old3",
        &[
            ("customer", 6003, "문의 old3"),
            ("customer", 2, "아직인가요"),
        ],
        false,
    );
    d.run();
    assert_eq!(d.captures(), 2);
    assert_eq!(d.counts(), (63, 0, 0));
}

#[test]
fn turning_the_app_switch_on_sends_only_what_comes_after() {
    let d = Desk::new("switch");
    d.put("A", &[("customer", 50, "첫 문의")], false);
    d.put("B", &[("customer", 60 * 200, "오래된 문의")], false);
    d.run();
    d.to_app("open", true);
    d.run();
    assert_eq!(d.captures(), 0);
    d.put("C", &[("customer", 10, "새 문의")], false);
    // Saving the rules again without changing this one loses nothing.
    d.to_app("open", true);
    d.run();
    assert_eq!(d.captures(), 1);
    d.put(
        "A",
        &[("customer", 50, "첫 문의"), ("customer", 4, "저기요?")],
        false,
    );
    d.run();
    assert_eq!(d.captures(), 1);
    // Off: what the rule put there is finished there, and stays here.
    d.to_app("open", false);
    d.run();
    assert_eq!((d.there(0), d.there(1)), ("done".into(), "done".into()));
    assert_eq!(d.counts(), (3, 0, 0));
}

#[test]
fn the_app_task_follows_the_rule_that_sends_it() {
    let d = Desk::new("reassign");
    d.store.conn().unwrap().execute_batch(TWO_AGENTS).unwrap();
    d.to_app("mine", true);
    d.put("A", &[("customer", 5, "배송 문의")], false);
    d.put("B", &[("customer", 4, "교환 문의")], false);
    d.assign("A", "ct:me");
    assert_eq!(d.captures(), 1);
    // Given to a colleague: finished in the app, still open here under the rule that takes everything.
    d.assign("A", "ct:col");
    d.run();
    assert_eq!(d.there(0), "done");
    let t = d.task("A");
    assert_eq!(
        (t["state"].as_str(), t["rule"].as_str()),
        (Some("reply"), Some("open"))
    );
    d.assign("A", "ct:me");
    assert_eq!(d.there(0), "todo");
    assert_eq!(d.task("A")["state"], "reply");
    // Sent by hand: no rule finishes it.
    d.act("B", "send");
    d.assign("B", "ct:col");
    d.run();
    assert_eq!(d.there(1), "todo");
    // A person opens the finished one in the app: theirs from then on.
    d.assign("A", "ct:col");
    assert_eq!(d.there(0), "done");
    d.tasks.edit(0, "status", json!("todo"));
    d.run();
    d.run();
    assert_eq!(d.there(0), "todo");
}

#[test]
fn an_update_keeps_the_state_of_the_tasks_in_the_app() {
    let sql = [
        TWO_AGENTS.to_string(),
        old_ticket("moved", 1440, "ct:col") + &old_link("moved", "T-1", "mine", "unmatched"),
        old_ticket("open", 1440, "ct:me") + &old_link("open", "T-2", "mine", ""),
        old_ticket("finished", 1440, "ct:me") + &old_link("finished", "T-3", "mine", ""),
    ]
    .concat();
    let d = upgraded("up-state", &sql, Value::Null);
    let now = chrono::Utc::now().to_rfc3339();
    for (r, s) in [("T-1", "done"), ("T-2", "todo"), ("T-3", "done")] {
        d.tasks.items.lock().unwrap().push(json!({ "ref": r, "title": "t", "body": "b", "status": s, "done_at": now, "priority_level": "medium" }));
    }
    for _ in 0..3 {
        d.run();
    }
    assert_eq!(
        (d.there(0), d.there(1), d.there(2)),
        ("done".into(), "todo".into(), "done".into())
    );
    assert_eq!(d.captures(), 0);
    let state = |id: &str| d.task(id)["state"].clone();
    assert_eq!(
        (state("moved"), state("open"), state("finished")),
        (json!("reply"), json!("reply"), json!("done"))
    );
    // The default rule of 0.2.0 no longer sends tasks, but it still finishes the one it made.
    d.assign("open", "ct:col");
    d.run();
    assert_eq!((d.there(1), state("open")), ("done".into(), json!("reply")));
}

#[test]
fn a_task_opened_by_a_person_ends_with_the_next_close() {
    let d = Desk::new("hold");
    let q = ("customer", 60, "배송 문의");
    d.put("A", &[q], false);
    d.run();
    d.act("A", "done");
    d.act("A", "reopen");
    d.run();
    assert_eq!(d.task("A")["state"], "reply");
    d.put("A", &[q, ("agent", 5, "보냈어요")], true);
    d.run();
    let t = d.task("A");
    assert_eq!(
        (t["state"].as_str(), t["done_by"].as_str()),
        (Some("done"), Some("source"))
    );
    // Opened again although it has ended: that same end does not close it.
    d.act("A", "reopen");
    d.run();
    d.run();
    assert_ne!(d.task("A")["state"], "done");
}

#[test]
fn numbers_of_people_are_hidden_and_order_numbers_are_not() {
    let m = crate::cx::util::mask_text;
    for (text, shown) in [
        ("900101-1234567", "900***-***4567"),
        ("9001011234567", "900******4567"),
        ("4111-1111-1111-1111", "411*-****-****-1111"),
        ("4111111111111111", "411*********1111"),
        ("378282246310005", "378********0005"),
        ("110-234-567890", "110-***-**7890"),
        ("010-1234-5678", "010-****-5678"),
        ("01012345678", "010****5678"),
        ("+82-10-1234-5678", "+82-1*-****-5678"),
        (
            "주민번호:900101-1234567입니다",
            "주민번호:900***-***4567입니다",
        ),
        ("계좌(110-234-567890)로", "계좌(110-***-**7890)로"),
    ] {
        assert_eq!(m(&format!("제 {text} 확인")), format!("제 {shown} 확인"));
    }
    for order in [
        "202612201234",
        "20261215001",
        "2026122012345",
        "주문 987654321",
        "1588-1234",
        "2026-12-20",
    ] {
        assert_eq!(m(order), order);
    }
    let d = Desk::new("mask-task");
    d.put(
        "A",
        &[(
            "customer",
            5,
            "제 주민번호 900101-1234567 카드 4111-1111-1111-1111 환불해주세요",
        )],
        false,
    );
    d.run();
    d.act("A", "send");
    let sent = d.tasks.item(0).to_string();
    assert!(
        !sent.contains("1234567") && !sent.contains("4111"),
        "{sent}"
    );
}

/// The chat server with one thing wrong: a chat whose messages are gone, or lists that never end.
struct Odd {
    inner: FakeChannel,
    gone: &'static str,
    endless: &'static str,
}
impl Http for Odd {
    fn get(&self, url: &str, h: &[(String, String)]) -> Result<Resp, String> {
        if !self.gone.is_empty() && url.contains(&format!("/{}/messages", self.gone)) {
            return Ok(Resp {
                status: 404,
                retry_after: None,
                body: "{}".into(),
            });
        }
        let mut r = self.inner.get(url, h)?;
        if !self.endless.is_empty() && url.contains("/user-chats?") {
            let mut v: Value = serde_json::from_str(&r.body).unwrap();
            if self.endless == "empty" && url.contains("since=") {
                v["userChats"] = json!([]);
            }
            v["next"] = if self.endless == "empty" {
                json!(format!("n{}", self.inner.seen.lock().unwrap().len()))
            } else {
                json!("0")
            };
            r.body = v.to_string();
        }
        Ok(r)
    }
}

#[test]
fn channel_talk_goes_on_after_a_lost_chat_and_stops_on_a_list_without_end() {
    let creds = Creds {
        key: "k".into(),
        secret: "s".into(),
        ..Default::default()
    };
    for (gone, endless, want) in [("o3", "", 29), ("", "empty", 30), ("", "same", 30)] {
        let store = store_in(&format!("odd-{gone}{endless}"));
        let inner = FakeChannel {
            chats: Mutex::new(vec![]),
            messages: Mutex::new(HashMap::new()),
            by: "createdAt",
            seen: Mutex::new(vec![]),
        };
        for i in 0..30 {
            let (id, at) = (format!("o{i}"), ms(&ago(100 + i)));
            inner.chats.lock().unwrap().push(json!({ "id": id, "channelId": "7", "userId": "u", "state": "opened", "createdAt": at, "updatedAt": at }));
            inner.messages.lock().unwrap().insert(id, vec![json!({ "id": "1", "personType": "user", "personId": "u", "createdAt": at, "plainText": "문의" })]);
        }
        let http = Odd {
            inner,
            gone,
            endless,
        };
        let mut c = Connector {
            kind: "channeltalk".into(),
            enabled: true,
            ..Default::default()
        };
        for _ in 0..2 {
            let r = connect::run(&store, &http, &creds, &mut c, false, 20);
            assert_eq!(
                (r.status.as_str(), r.error),
                ("done", None),
                "{gone}{endless}"
            );
        }
        assert_eq!(store.ticket_count(), want, "{gone}{endless}");
        assert!(http.inner.seen.lock().unwrap().len() < 80);
    }
}
