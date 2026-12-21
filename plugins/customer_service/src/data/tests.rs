//! End to end through the `call` methods other plugins use: CSV text in, object, metrics, queries, AI values,
//! feedback and approvals. No model calls (those need the app).
use crate::data::app::App;
use serde_json::{Value, json};
use std::sync::Arc;

const CSV: &str = "id,at,closed,channel,mins,amount,body
Q1,2026-12-01 09:00,2026-12-01 09:30,chat,10,100,환불 원해요
Q2,2026-12-01 10:00,2026-12-01 12:00,mail,50,200,배송 언제 와요
Q3,2026-12-02 09:00,2026-12-02 09:20,chat,30,300,환불 해주세요
Q4,2026-12-03 09:00,2026-12-03 09:59,phone,90,400,쿠폰이 안 돼요
Q5,2026-12-03 11:00,,chat,20,1000000000,교환하고 싶어요
";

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

fn values(q: &Value) -> Vec<f64> {
    q["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["value"].as_f64().unwrap())
        .collect()
}

#[test]
fn csv_to_metrics_queries_and_approvals() {
    let dir = std::env::temp_dir().join(format!("data-link-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let app = Arc::new(App::new(crate::link::Link::alone("data")));
    app.handle("activate", &json!({ "host": { "data_dir": dir, "db_path": dir.join("customer_service.sqlite"), "lang": "ko", "config": { "model": "auto" } } }))
        .unwrap();

    let src = call(
        &app,
        "add_source",
        json!({ "kind": "csv_file", "name": "문의 시트", "text": CSV }),
    );
    assert_eq!(src["status"], "ok");
    assert_eq!(src["rows"], 5);
    assert_eq!(
        call_err(
            &app,
            "add_source",
            json!({ "kind": "csv_url", "url": "file:///x" })
        ),
        "error.invalid_url"
    );

    let draft = call(
        &app,
        "draft_object",
        json!({ "source": src["id"], "table": "문의 시트" }),
    );
    assert_eq!(draft["key"], "id");
    assert_eq!(draft["time"], "at");
    let mut obj = draft.clone();
    obj["name"] = json!("문의");
    let obj = call(&app, "save_object", json!({ "object": obj }));
    let oid = obj["id"].as_str().unwrap().to_string();

    let preview = call(&app, "preview", json!({ "object": oid, "limit": 2 }));
    assert_eq!(preview["rows"].as_array().unwrap().len(), 2);

    let range = json!({ "from": "2026-12-01", "to": "2026-12-03", "grain": "day" });
    let count = call(
        &app,
        "save_metric",
        json!({ "name": "문의 수", "calc": "aggregate", "object": oid, "agg": "count", "unit": "건" }),
    );
    let mut a = range.clone();
    a["metric"] = count["id"].clone();
    let q = call(&app, "query", a.clone());
    assert_eq!(values(&q), vec![2.0, 1.0, 2.0]);
    assert_eq!(q["total"], 5.0);
    assert_eq!(q["unit"], "건");
    assert_eq!(q["good_direction"], "up");

    a["by"] = json!("channel");
    let by = call(&app, "query", a.clone());
    let chat: f64 = by["series"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["by"] == "chat")
        .map(|p| p["value"].as_f64().unwrap())
        .sum();
    assert_eq!(chat, 3.0);

    let p90 = call(
        &app,
        "save_metric",
        json!({ "name": "첫 응답 P90", "calc": "aggregate", "object": oid, "agg": "p90", "field": "mins", "unit": "분", "good_direction": "down", "target": 30 }),
    );
    assert_eq!(p90["agg"], "percentile");
    let q = call(
        &app,
        "query",
        json!({ "metric": "첫 응답 P90", "from": "2026-12-01", "to": "2026-12-03" }),
    );
    assert!((q["total"].as_f64().unwrap() - 74.0).abs() < 1e-9);
    assert_eq!(values(&q), vec![46.0, 30.0, 83.0]);
    assert_eq!(q["target"], 30.0);

    let sla = call(
        &app,
        "save_metric",
        json!({ "name": "SLA", "calc": "aggregate", "object": oid, "agg": "sla", "sla": { "start": "at", "end": "closed", "minutes": 60, "goal": 95 }, "unit": "%" }),
    );
    let mut s = range.clone();
    s["metric"] = sla["id"].clone();
    let q = call(&app, "query", s);
    assert_eq!(q["total"], 75.0);
    assert_eq!(q["sla_goal"], 95.0);

    let sum = call(
        &app,
        "save_metric",
        json!({ "name": "매출", "calc": "aggregate", "object": oid, "agg": "sum", "field": "amount", "unit": "원",
        "filters": [{ "field": "channel", "op": "in", "values": ["chat", "phone"] }] }),
    );
    let mut s = range.clone();
    s["metric"] = sum["id"].clone();
    s["grain"] = json!("week");
    let q = call(&app, "query", s);
    assert_eq!(q["total"], 1_000_000_800.0);
    assert_eq!(q["series"][0]["t"], "2026-11-30");
    assert_eq!(
        call(
            &app,
            "format_value",
            json!({ "value": q["total"], "unit": "원" })
        )["text"],
        "10억원"
    );

    let ratio = call(
        &app,
        "save_metric",
        json!({ "name": "건당 매출", "calc": "derived", "derived": { "op": "ratio", "a": "매출", "b": "문의 수" }, "unit": "원" }),
    );
    assert_eq!(ratio["derived"]["a"], sum["id"]);
    let mut s = range.clone();
    s["metric"] = ratio["id"].clone();
    let q = call(&app, "query", s);
    assert_eq!(q["total"], 200_000_160.0);
    assert_eq!(values(&q), vec![50.0, 300.0, 500_000_200.0]);
    assert_eq!(
        call_err(&app, "delete_metric", json!({ "id": sum["id"] })),
        "error.metric_in_use"
    );

    // Extra filters from the caller narrow a saved metric.
    let mut s = range.clone();
    s["metric"] = count["id"].clone();
    s["filters"] = json!([{ "field": "mins", "op": "gte", "values": [30] }]);
    assert_eq!(call(&app, "query", s)["total"], 3.0);
    assert_eq!(
        call_err(
            &app,
            "query",
            json!({ "metric": "문의 수", "grain": "year" })
        ),
        "error.bad_grain"
    );

    // An AI property with values (written as the model would) can filter and split metrics.
    let prop = call(
        &app,
        "save_ai_property",
        json!({ "name": "VOC 분류", "object": oid, "kind": "classify", "inputs": ["body"], "run": "manual",
        "categories": [{ "value": "환불", "rule": "돈을 돌려 달라" }, { "value": "기타", "rule": "" }] }),
    );
    let pid = prop["id"].as_str().unwrap().to_string();
    let store = crate::data::store::Store::new(&dir, &dir.join("customer_service.sqlite"));
    for (k, v, c) in [
        ("Q1", "환불", 0.9),
        ("Q2", "기타", 0.8),
        ("Q3", "환불", 0.4),
        ("Q4", "기타", 0.9),
        ("Q5", "기타", 0.9),
    ] {
        store.ai_save(&pid, k, v, c, "body: x").unwrap();
    }
    let refund = call(
        &app,
        "save_metric",
        json!({ "name": "환불 문의 수", "calc": "aggregate", "object": oid, "agg": "count",
        "filters": [{ "field": format!("ai:{pid}"), "op": "eq", "values": ["환불"] }] }),
    );
    let mut s = range.clone();
    s["metric"] = refund["id"].clone();
    assert_eq!(call(&app, "query", s.clone())["total"], 2.0);
    s["metric"] = count["id"].clone();
    s["by"] = json!(format!("ai:{pid}"));
    let split = call(&app, "query", s);
    assert!(
        split["series"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["by"] == "환불")
    );

    let recs = call(
        &app,
        "records",
        json!({ "object": oid, "q": "환불", "sort": { "field": "mins", "dir": "desc" }, "columns": ["mins", format!("ai:{pid}")] }),
    );
    assert_eq!(recs["total"], 2);
    assert_eq!(recs["rows"][0]["id"], "Q3");
    assert_eq!(recs["rows"][0][format!("ai:{pid}")], "환불");

    // Feedback: a fixed value waits for approval, then becomes a prompt example.
    call(
        &app,
        "feedback",
        json!({ "property": pid, "key": "Q2", "verdict": "fixed", "value": "환불" }),
    );
    call(
        &app,
        "feedback",
        json!({ "property": pid, "key": "Q1", "verdict": "ok" }),
    );
    assert_eq!(
        call_err(
            &app,
            "feedback",
            json!({ "property": pid, "key": "Q1", "verdict": "fixed", "value": "없는 값" })
        ),
        "error.bad_value"
    );
    let pending = call(&app, "approvals", json!({ "status": "pending" }));
    let fix = pending["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kind"] == "fixed_value")
        .unwrap()
        .clone();
    assert_eq!(fix["items"][0]["after"], "환불");
    assert!(store.ai_examples(&pid, 10).is_empty());
    call(&app, "approve", json!({ "id": fix["id"] }));
    assert_eq!(store.ai_examples(&pid, 10).len(), 1);
    let res = call(&app, "ai_results", json!({ "id": pid, "filter": "wrong" }));
    assert_eq!(res["total"], 1);
    assert_eq!(res["accuracy"], 50.0);

    // A new definition for a property with values goes to approval; approving it clears values made with the old one.
    let mut changed = prop.clone();
    changed["categories"] =
        json!([{ "value": "환불", "rule": "환불, 결제 취소" }, { "value": "기타", "rule": "" }]);
    let r = call(&app, "save_ai_property", json!({ "property": changed }));
    let ap = r["approval"].clone();
    assert_eq!(ap["kind"], "criteria_change");
    assert_eq!(
        store.ai_property(&pid).unwrap().categories[0].rule,
        "돈을 돌려 달라"
    );
    call(&app, "approve", json!({ "id": ap["id"] }));
    assert_eq!(
        store.ai_property(&pid).unwrap().categories[0].rule,
        "환불, 결제 취소"
    );
    assert_eq!(store.ai_keys(&pid).len(), 1);

    // A metric change proposed by another plugin waits for a person.
    let r = call(
        &app,
        "save_metric",
        json!({ "metric": { "name": "주간 문의 수", "calc": "aggregate", "object": oid, "agg": "count", "grain": "week" }, "propose": true }),
    );
    assert!(call_err(&app, "metric", json!({ "id": "주간 문의 수" })) == "error.no_metric");
    call(&app, "approve", json!({ "id": r["approval"]["id"] }));
    assert_eq!(
        call(&app, "metric", json!({ "id": "주간 문의 수" }))["grain"],
        "week"
    );

    let ov = call(&app, "overview", json!({}));
    assert_eq!(ov["objects"][0]["rows"], 5);
    assert!(ov["metrics"].as_array().unwrap().len() >= 6);

    let removed = call(&app, "remove_source", json!({ "id": src["id"] }));
    assert_eq!(removed["removed"]["objects"], 1);
    assert!(
        call(&app, "metrics", json!({}))["metrics"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn typed_in_tables_keep_their_kinds() {
    let dir = std::env::temp_dir().join(format!("data-link-manual-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let app = Arc::new(App::new(crate::link::Link::alone("data")));
    app.handle("activate", &json!({ "host": { "data_dir": dir, "db_path": dir.join("d.sqlite"), "lang": "en", "config": {} } })).unwrap();
    let src = call(
        &app,
        "add_source",
        json!({ "kind": "manual", "name": "Targets", "columns": [{ "name": "month", "kind": "date" }, { "name": "goal", "kind": "number" }], "rows": [["2026-12-01", "1,000"], ["2026-11-01", "800"]] }),
    );
    assert_eq!(src["rows"], 2);
    let edited = call(
        &app,
        "save_manual",
        json!({ "id": src["id"], "columns": [{ "name": "month", "kind": "date" }, { "name": "goal", "kind": "number" }, { "name": "note", "kind": "text" }], "rows": [["2026-12-01", "1200", "x"]] }),
    );
    assert_eq!(edited["tables"][0]["columns"].as_array().unwrap().len(), 3);
    assert_eq!(edited["rows"], 1);
    let p = call(&app, "preview", json!({ "source": src["id"] }));
    assert_eq!(p["rows"][0][1], 1200);
    let _ = std::fs::remove_dir_all(dir);
}
