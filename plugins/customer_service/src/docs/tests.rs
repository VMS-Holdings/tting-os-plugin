use crate::docs::app::App;
use crate::docs::model::{KmsItem, Scope};
use crate::docs::search::search;
use crate::docs::store::Store;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "customer_service_docs_test_{name}_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn app_with_vault(name: &str) -> (Arc<App>, PathBuf, PathBuf) {
    let root = temp(name);
    let vault = root.join("vault");
    let data = root.join("data");
    fs::create_dir_all(vault.join("CS/정책")).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::write(
        vault.join("CS/정책/반품정책.md"),
        "# 반품 정책\n\n## 4절 불량 판정\n\n봉제 불량, 오염, 파손과 함께 지퍼, 단추 등 부자재 고장은 상품 불량으로 판정한다. 불량 교환과 반품은 수령일로부터 30일 이내 고객센터에 접수된 건에 한해 처리한다.\n\n## 5절 배송비\n\n상품 불량으로 인한 교환은 왕복 배송비를 회사가 부담한다. 단순 변심은 고객이 왕복 배송비를 낸다.\n",
    )
    .unwrap();
    fs::write(vault.join("CS/정책/환불일정.txt"), "카드 결제는 반품 상품이 창고에 도착한 뒤 3영업일 안에 취소된다. 카드사에 따라 반영까지 3-5일 더 걸릴 수 있다.").unwrap();
    fs::write(vault.join("CS/정책/메모.docx"), "ignored").unwrap();
    let app = Arc::new(App::new(crate::link::Link::alone("docs")));
    let host = json!({ "dir": env!("CARGO_MANIFEST_DIR"), "data_dir": data, "vaults": { "회사": vault }, "config": { "model": "auto" }, "lang": "ko" });
    app.handle("activate", &json!({ "host": host })).unwrap();
    (app, vault, data)
}

fn vault_scope(app: &App) -> Scope {
    let sc = Scope {
        id: "a1a1a1a1a1a1a1a1".into(),
        kind: "vault".into(),
        vault: Some("회사".into()),
        folder: Some("CS/정책".into()),
        name: "CS/정책".into(),
        enabled: true,
        status: "pending".into(),
        added_at: "x".into(),
        ..Default::default()
    };
    app.store().put_scope(&sc).unwrap();
    sc
}

#[test]
fn indexes_only_changed_files_and_drops_removed_ones() {
    let (app, vault, _) = app_with_vault("index");
    let sc = vault_scope(&app);
    let store: Store = app.store();
    app.run_index(None, false);
    let docs = store.docs(&sc.id);
    assert_eq!(docs.len(), 2, "docx is skipped");
    assert!(docs.iter().all(|d| d.status == "ok"));
    let scope = store.scope(&sc.id).unwrap();
    assert_eq!(scope.status, "ok");
    assert_eq!(scope.changed, 0);
    let vaults = app.env().vaults;
    assert_eq!(
        crate::docs::index::plan(&store, &scope, &vaults)
            .unwrap()
            .count(),
        0
    );

    // Same bytes, new time: not counted as changed. New bytes: counted.
    let md = vault.join("CS/정책/반품정책.md");
    let text = fs::read_to_string(&md).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(&md, &text).unwrap();
    assert_eq!(
        crate::docs::index::plan(&store, &scope, &vaults)
            .unwrap()
            .count(),
        0
    );
    fs::write(&md, format!("{text}\n## 6절 해외 배송\n\n해외 배송 주문은 교환 없이 반품만 받는다. 국제 운임은 고객이 부담한다.\n")).unwrap();
    fs::remove_file(vault.join("CS/정책/환불일정.txt")).unwrap();
    let plan = crate::docs::index::plan(&store, &scope, &vaults).unwrap();
    assert_eq!(plan.count(), 2);
    app.run_index(None, false);
    assert_eq!(store.docs(&sc.id).len(), 1);
    let (hits, _) = search(&store, "해외 배송 주문", std::slice::from_ref(&sc.id), 5);
    assert!(hits[0].text.contains("국제 운임"), "{:?}", hits[0]);
    let (hits, _) = search(&store, "카드 취소", std::slice::from_ref(&sc.id), 5);
    assert!(
        hits.iter().all(|h| !h.text.contains("3영업일")),
        "removed file is gone from the index"
    );
}

#[test]
fn search_finds_japanese_and_chinese_paragraphs() {
    let (app, vault, _) = app_with_vault("unspaced");
    let sc = vault_scope(&app);
    fs::write(vault.join("CS/정책/配送.md"), "# 配送\n\n## お届け\n\nご決済の翌営業日に出荷します。\n\n## 遅延\n\n配送が遅れたご注文には、300円分のクーポンを差し上げます。\n").unwrap();
    fs::write(vault.join("CS/정책/说明.md"), "# 说明\n\n## 时间\n\n付款后的下一个工作日发货。\n\n## 延误\n\n延误的订单将赠送一张15元优惠券。\n").unwrap();
    app.run_index(None, false);
    let best = |q: &str| {
        search(&app.store(), q, std::slice::from_ref(&sc.id), 5).0[0]
            .text
            .clone()
    };
    assert!(best("配送が遅れたとき、お客様にはどう対応しますか?").contains("300円"));
    assert!(best("配送延误时,我们会为客户做些什么?").contains("15元"));
}

#[test]
fn search_finds_korean_paragraphs_with_particles() {
    let (app, _, _) = app_with_vault("search");
    let sc = vault_scope(&app);
    app.run_index(None, false);
    let store = app.store();
    let (hits, terms) = search(
        &store,
        "지퍼 불량으로 교환하면 왕복 배송비는 누가 내나요?",
        std::slice::from_ref(&sc.id),
        12,
    );
    assert!(terms.contains(&"배송비".to_string()));
    assert!(!hits.is_empty());
    assert!(
        hits[0].text.contains("왕복 배송비") || hits[0].text.contains("지퍼"),
        "{}",
        hits[0].text
    );
    assert_eq!(hits[0].rel, "회사/CS/정책/반품정책.md");
    assert!(hits.iter().any(|h| h.loc == "4절 불량 판정"));
    // A disabled scope is not searched; nothing in scope gives nothing.
    assert!(search(&store, "지퍼", &[], 12).0.is_empty());
    assert!(
        search(&store, "우주선 발사", std::slice::from_ref(&sc.id), 12)
            .0
            .is_empty()
    );
}

#[test]
fn ask_without_passages_does_not_call_the_model() {
    let (app, _, _) = app_with_vault("ask");
    vault_scope(&app);
    app.run_index(None, false);
    // No host is attached: a model call would time out, so a quick answer proves it was not made.
    let started = std::time::Instant::now();
    let r = app
        .call("ask", &json!({ "question": "우주선 발사 일정" }))
        .unwrap();
    assert_eq!(r["found"], false);
    assert_eq!(r["searched"], 0);
    assert!(started.elapsed().as_secs() < 5);
    let qs = app.call("questions", &json!({})).unwrap();
    assert_eq!(qs["questions"][0]["question"], "우주선 발사 일정");
}

#[test]
fn file_scopes_must_be_inside_the_data_folder() {
    let (app, vault, data) = app_with_vault("files");
    let outside = app.call(
        "add_scope",
        &json!({ "kind": "file", "path": vault.join("CS/정책/반품정책.md") }),
    );
    assert_eq!(outside.unwrap_err().1, "error.file_missing");
    let drop = data.join("drops/x1/스캔본.pdf");
    fs::create_dir_all(drop.parent().unwrap()).unwrap();
    fs::write(&drop, b"%PDF-1.4 broken").unwrap();
    let sc = app
        .call("add_scope", &json!({ "kind": "file", "path": drop }))
        .unwrap();
    let id = sc["id"].as_str().unwrap().to_string();
    for _ in 0..100 {
        if app
            .store()
            .scope(&id)
            .is_some_and(|s| s.status != "pending" && s.status != "indexing")
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let s = app.store().scope(&id).unwrap();
    assert_eq!(s.status, "error");
    assert_eq!(s.error.as_deref(), Some("error.pdf"));
    app.call("remove_scope", &json!({ "id": id })).unwrap();
    assert!(!drop.exists());
    let bad = app.call(
        "add_scope",
        &json!({ "kind": "vault", "vault": "회사", "folder": "../.." }),
    );
    assert_eq!(bad.unwrap_err().1, "error.bad_folder");
}

#[test]
fn mcp_search_reads_the_same_index() {
    let (app, _, _) = app_with_vault("mcp");
    vault_scope(&app);
    app.run_index(None, false);
    let r = crate::docs::mcp::call(
        &app.store(),
        "customer_service_ask_documents",
        &json!({ "question": "카드 결제 취소는 언제 되나요" }),
    );
    let summary = r["content"][0]["text"].as_str().unwrap();
    assert!(
        summary.contains("[1] 회사/CS/정책/환불일정.txt"),
        "{summary}"
    );
    let data: serde_json::Value =
        serde_json::from_str(r["content"][1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(data["passages"][0]["n"], 1);
    assert_eq!(crate::docs::mcp::tools().as_array().unwrap().len(), 2);
}

#[test]
fn saved_markdown_lists_sources() {
    let (app, _, _) = app_with_vault("md");
    let item = crate::docs::model::KmsItem {
        id: "x".into(),
        kind: "faq".into(),
        object_name: "문의".into(),
        title: "불량 교환 배송비는 누가 내나요?".into(),
        answer: vec![crate::docs::model::Sentence {
            text: "상품 불량이면 왕복 배송비는 회사가 내요.".into(),
            cites: vec![1],
        }],
        citations: vec![crate::docs::model::Cite {
            n: 1,
            kind: "doc".into(),
            rel: "회사/CS/정책/반품정책.md".into(),
            loc: "5절 배송비".into(),
            ..Default::default()
        }],
        records: 52,
        status: "draft".into(),
        ..Default::default()
    };
    let md = crate::docs::kms::markdown(&app, &item);
    assert!(
        md.starts_with(
            "# 불량 교환 배송비는 누가 내나요?\n\n상품 불량이면 왕복 배송비는 회사가 내요.[1]\n"
        ),
        "{md}"
    );
    assert!(
        md.contains("- [1] 회사/CS/정책/반품정책.md (5절 배송비)"),
        "{md}"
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
fn a_listed_item_keeps_the_task_made_from_it() {
    let (app, _, _) = app_with_vault("task");
    let item = KmsItem {
        id: "a1a1a1a1a1a1a1a1".into(),
        kind: "faq".into(),
        task_ref: Some("#1".into()),
        ..Default::default()
    };
    app.store().put_kms(&item).unwrap();
    let r = app.call("kms_items", &json!({})).unwrap();
    assert_eq!(r["items"][0]["task_ref"], "#1");
}
