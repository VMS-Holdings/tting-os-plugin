//! Domeggook Open API: https://openapi.domeggook.com/ko/
//! One key may call 180 times a minute and 15,000 times a day.
use crate::link::page::{clean, images, sources};
use crate::link::{Found, FoundOption};
use crate::net::{Fail, Http, Req, Resp, json};
use crate::util::number;
use serde_json::Value;
use url::Url;

const API: &str = "https://www.domeggook.com/ssl/api/";
const PER_PAGE: u32 = 100;
/// More than 180 calls in a minute shut the key out for three minutes.
const SHUT_OUT: u64 = 180;

#[derive(Debug, Clone, Default)]
pub struct Query {
    pub words: String,
    pub price_from: Option<f64>,
    pub price_to: Option<f64>,
    pub stock_from: Option<i64>,
}

/// One page of search results, newest first, and whether more follow. Pages start at 1.
pub fn search(
    http: &dyn Http,
    key: &str,
    q: &Query,
    page: u32,
) -> Result<(Vec<Found>, bool), Fail> {
    let words = q.words.trim();
    let (korean, _, lost) = encoding_rs::EUC_KR.encode(words);
    // The guide asks for EUC-KR words while its own example has them in UTF-8, so an empty answer is asked again.
    let mut forms: Vec<&[u8]> = vec![words.as_bytes()];
    if !lost && !words.is_ascii() {
        forms.insert(0, &korean);
    }
    let mut got = (vec![], false);
    for kw in forms {
        let mut url = format!(
            "{API}?ver=4.1&mode=getItemList&market=dome&om=json&so=da&sz={PER_PAGE}&pg={}",
            page.max(1)
        );
        put(&mut url, "aid", key.trim().as_bytes());
        if !words.is_empty() {
            put(&mut url, "kw", kw);
        }
        if let Some(n) = q.price_from {
            put(
                &mut url,
                "mnp",
                format!("{:.0}", n.max(0.0).ceil()).as_bytes(),
            );
        }
        if let Some(n) = q.price_to {
            put(
                &mut url,
                "mxp",
                format!("{:.0}", n.max(0.0).floor()).as_bytes(),
            );
        }
        let v = answer(http.send(Req::get(url))?)?;
        let rows = each(&v["list"]["item"]);
        if rows.is_empty() {
            continue;
        }
        let head = &v["header"];
        let more =
            int(&head["currentPage"]).unwrap_or(0) < int(&head["numberOfPages"]).unwrap_or(0);
        let enough = |f: &Found| {
            q.stock_from
                .is_none_or(|least| f.stock.is_none_or(|n| n >= least))
        };
        got = (
            rows.into_iter().filter_map(row).filter(enough).collect(),
            more,
        );
        break;
    }
    Ok(got)
}

/// One product with its options, stock, delivery fee and whether its images may be used.
pub fn item(http: &dyn Http, key: &str, no: &str) -> Result<Found, Fail> {
    let mut url = format!("{API}?ver=4.6&mode=getItemView&om=json");
    put(&mut url, "aid", key.trim().as_bytes());
    put(&mut url, "no", no.trim().as_bytes());
    let v = answer(http.send(Req::get(url))?)?;
    let (basis, qty) = (&v["basis"], &v["qty"]);
    let Some(no) = int(&basis["no"]) else {
        return Err(Fail::Bad);
    };
    // Domeggook sells in bulk and Domeme by the piece. A product may be in only one of them.
    let on = |side: &str| tiers(&v["price"][side]).is_some() && !is(&v["channel"][side], "false");
    let side = if !on("dome") && on("supply") {
        "supply"
    } else {
        "dome"
    };
    let unit = int(&qty[if side == "dome" {
        "domeUnit"
    } else {
        "supplyUnit"
    }])
    .unwrap_or(1);
    let moq = if side == "dome" {
        int(&qty["domeMoq"]).unwrap_or(unit)
    } else {
        unit
    }
    .max(1);
    let price = tiers(&v["price"][side])
        .map(|t| at_quantity(&t, moq))
        .unwrap_or(0.0);
    let stock = int(&qty["inventory"]);
    let options = options(&v["selectOpt"], side);
    let status = text(&basis["status"]);
    let ended = status == "판매종료";
    let out =
        stock == Some(0) || (!options.is_empty() && options.iter().all(|o| o.stock == Some(0)));
    let address = home(no);
    let pictures = ["original", "large"]
        .iter()
        .find_map(|k| v["thumb"][*k].as_str())
        .map(String::from);
    let pictures = pictures.into_iter().chain(sources(
        v["desc"]["contents"]["item"].as_str().unwrap_or_default(),
    ));
    Ok(Found {
        no: no.to_string(),
        name: text(&basis["title"]),
        images: Url::parse(&address)
            .map(|u| images(&u, pictures))
            .unwrap_or_default(),
        url: address,
        seller: [&v["seller"]["nick"], &v["seller"]["id"]]
            .into_iter()
            .map(text)
            .find(|s| !s.is_empty())
            .unwrap_or_default(),
        price,
        currency: "KRW".into(),
        local_fee: delivery(&v["deli"], side, moq),
        stock,
        moq,
        options,
        image_ok: match &v["desc"]["license"]["usable"] {
            u if is(u, "true") => Some(true),
            u if is(u, "false") => Some(false),
            _ => None,
        },
        // `기간종료` can be opened again by the seller, so it is not the end of the product.
        sold_out: ended || out || !on(side) || (!status.is_empty() && status != "판매중"),
        ended,
    })
}

fn put(url: &mut String, name: &str, value: &[u8]) {
    url.push_str(&format!("&{name}="));
    url.extend(url::form_urlencoded::byte_serialize(value));
}

fn home(no: i64) -> String {
    format!("https://domeggook.com/{no}")
}

/// What is inside `domeggook`. Errors come with status 200:
/// https://openapi.domeggook.com/ko/articles/표준오류메세지-7a511249
fn answer(r: Resp) -> Result<Value, Fail> {
    let body: Option<Value> = serde_json::from_slice(&r.body).ok();
    if let Some(e) = body
        .as_ref()
        .map(|b| &b["errors"])
        .filter(|e| e.is_object())
    {
        return Err(match int(&e["code"]) {
            Some(20 | 401 | 403) => Fail::Auth,
            Some(40) => Fail::Gone,
            Some(429) => Fail::Rate(SHUT_OUT),
            code => {
                let said = [&e["dmessage"], &e["message"]]
                    .into_iter()
                    .map(text)
                    .find(|s| !s.is_empty());
                Fail::Said(said.unwrap_or_else(|| code.unwrap_or_default().to_string()))
            }
        });
    }
    if r.status == 429 && !r.headers.contains_key("retry-after") {
        return Err(Fail::Rate(SHUT_OUT));
    }
    json(r)?;
    match body {
        Some(mut b) if b["domeggook"].is_object() => Ok(b["domeggook"].take()),
        _ => Err(Fail::Bad),
    }
}

fn row(v: &Value) -> Option<Found> {
    let no = int(&v["no"])?;
    let stock = int(&v["qty"]["inventory"]);
    let address = home(no);
    let picture = v["thumb"].as_str().map(|s| s.trim().to_string());
    Some(Found {
        no: no.to_string(),
        name: text(&v["title"]),
        images: Url::parse(&address)
            .map(|u| images(&u, picture))
            .unwrap_or_default(),
        url: address,
        seller: [&v["nick"], &v["id"]]
            .into_iter()
            .map(text)
            .find(|s| !s.is_empty())
            .unwrap_or_default(),
        price: num(&v["price"]).unwrap_or(0.0),
        currency: "KRW".into(),
        local_fee: if is(&v["deli"]["who"], "S") {
            Some(0.0)
        } else {
            num(&v["deli"]["fee"])
        },
        stock,
        moq: int(&v["unitQty"]).unwrap_or(1).max(1),
        sold_out: stock == Some(0),
        ..Found::default()
    })
}

/// Options that people can choose on this side. Format:
/// https://openapi.domeggook.com/ko/articles/상품상세정보-933abc24 (the attached document)
fn options(v: &Value, side: &str) -> Vec<FoundOption> {
    let v = match v {
        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        v => v.clone(),
    };
    let (seen, extra) = if side == "dome" {
        ("dom", "domPrice")
    } else {
        ("sup", "supPrice")
    };
    let counted = is(&v["type"], "combination");
    let mut out: Vec<FoundOption> = vec![];
    for (code, o) in v["data"].as_object().into_iter().flatten() {
        // `hid` 0: on sale, 1: shown but ended, 2: hidden.
        let hid = int(&o["hid"]).unwrap_or(0);
        let name = text(&o["name"]);
        if name.is_empty() || hid == 2 || !is(&o[seen], "1") {
            continue;
        }
        // The code is a position and the hash changes with the price. After either, a key would point at
        // another option or at none; the name does neither.
        let key = if out.iter().any(|x| x.key == name) {
            format!("{name}#{code}")
        } else {
            name.clone()
        };
        out.push(FoundOption {
            key,
            name,
            extra: num(&o[extra]).unwrap_or(0.0),
            stock: if hid != 0 {
                Some(0)
            } else {
                int(&o["qty"]).filter(|_| counted)
            },
        });
    }
    out
}

/// `3960` or `1+3800|20+3500|50+3300`: the price from each quantity.
fn tiers(v: &Value) -> Option<Vec<(i64, f64)>> {
    let s = text(v);
    let list: Vec<(i64, f64)> = s
        .split('|')
        .filter_map(|t| match t.split_once('+') {
            Some((from, price)) => Some((from.trim().parse().ok()?, number(price)?)),
            None => Some((1, number(t)?)),
        })
        .collect();
    Some(list).filter(|l| !l.is_empty())
}

fn at_quantity(tiers: &[(i64, f64)], qty: i64) -> f64 {
    tiers
        .iter()
        .rfind(|(from, _)| *from <= qty)
        .or(tiers.first())
        .map_or(0.0, |t| t.1)
}

/// The fee of the smallest order. `None` when the seller does not show it.
fn delivery(deli: &Value, side: &str, qty: i64) -> Option<f64> {
    let own = &deli[side];
    let way = if own.is_object() { own } else { &deli["dome"] };
    let pay = [&own["pay"], &deli["pay"]]
        .into_iter()
        .map(text)
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    if pay == "무료배송" {
        return Some(0.0);
    }
    match text(&way["type"]).as_str() {
        "수량별차등" => tiers(&way["tbl"]).map(|t| at_quantity(&t, qty)),
        // `50+2500|100+2000`: 2,500 up to 50 pieces, then 2,000 for every 100 more.
        "수량별비례" => {
            let t = tiers(&way["tbl"])?;
            let (first, fee) = t[0];
            let (step, more) = *t.get(1).unwrap_or(&t[0]);
            let over = (qty - first).max(0);
            Some(fee + more * (over as f64 / step.max(1) as f64).ceil())
        }
        "금액비노출" => None,
        _ => num(&way["fee"]),
    }
}

// The JSON is made from XML: numbers and booleans may be words, a list of one is not a list, an empty one is "".

fn each(v: &Value) -> Vec<&Value> {
    match v {
        Value::Array(a) => a.iter().collect(),
        Value::Object(_) => vec![v],
        _ => vec![],
    }
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => clean(s, 300),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| number(v.as_str()?))
}

fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| num(v).map(|n| n as i64))
}

fn is(v: &Value, word: &str) -> bool {
    text(v) == word
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{Mock, ok};
    use serde_json::json;

    fn listed(page: i64, pages: i64, items: Value) -> Resp {
        ok(json!({"domeggook": {
            "header": {"numberOfItems": "3", "currentPage": page.to_string(), "numberOfPages": pages},
            "list": {"item": items}
        }}))
    }

    fn row_of(no: i64, stock: Value) -> Value {
        json!({
            "no": no, "title": " 머그컵 &amp; <b>받침</b> ", "thumb": "https://img.example.com//a_img_330?hash=1",
            "id": "seller1", "nick": "", "price": "3300", "unitQty": "3",
            "deli": {"who": "P", "fee": "3000"}, "qty": {"inventory": stock}
        })
    }

    #[test]
    fn searches_newest_first_with_conditions() {
        let m = Mock::new(|_| {
            listed(
                1,
                4,
                json!([
                    row_of(11, json!("30432")),
                    row_of(12, json!("5")),
                    row_of(13, Value::Null)
                ]),
            )
        });
        let q = Query {
            words: "mug".into(),
            price_from: Some(3000.0),
            price_to: Some(20000.0),
            stock_from: Some(50),
        };
        let (found, more) = search(&m, "K E&Y", &q, 1).unwrap();
        assert!(more);
        assert_eq!(
            found.iter().map(|f| f.no.as_str()).collect::<Vec<_>>(),
            ["11", "13"]
        );
        let f = &found[0];
        assert_eq!(
            (f.name.as_str(), f.seller.as_str(), f.url.as_str()),
            ("머그컵 & 받침", "seller1", "https://domeggook.com/11")
        );
        assert_eq!(
            (f.price, f.moq, f.stock, f.local_fee),
            (3300.0, 3, Some(30432), Some(3000.0))
        );
        assert_eq!(f.images, ["https://img.example.com//a_img_330?hash=1"]);
        let asked = m.asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        for part in [
            "GET https://www.domeggook.com/ssl/api/?",
            "mode=getItemList",
            "so=da",
            "pg=1",
            "kw=mug",
            "mnp=3000",
            "mxp=20000",
            "aid=K+E%26Y",
        ] {
            assert!(asked[0].contains(part), "{part}");
        }
    }

    #[test]
    fn asks_in_the_other_encoding_when_nothing_comes() {
        let m = Mock::new(|r| {
            if r.url.contains("kw=%EC") {
                listed(2, 2, row_of(7, json!(1)))
            } else {
                listed(0, 0, json!(""))
            }
        });
        let q = Query {
            words: "컵".into(),
            ..Query::default()
        };
        let (found, more) = search(&m, "key", &q, 2).unwrap();
        assert_eq!((found.len(), more), (1, false));
        let asked = m.asked.lock().unwrap();
        assert!(
            asked[0].contains("kw=%C4%C5") && asked[1].contains("kw=%EC%BB%B5"),
            "{asked:?}"
        );
    }

    fn viewed() -> Value {
        let opt = |name: &str, dom: i64, price: i64, qty: i64, hid: i64| json!({"name": name, "dom": dom, "domPrice": price, "sup": 1, "supPrice": 50, "qty": qty, "hid": hid, "hash": "h"});
        let select = json!({"type": "combination", "data": {
            "00_00": opt("빨강/L", 1, 0, 100, 0),
            "00_01": opt("빨강/XL", 1, 200, 0, 0),
            "01_00": opt("노랑/L", 1, 100, 5, 1),
            "01_01": opt("노랑/XL", 1, 100, 5, 2),
            "02_00": opt("블랙/L", 0, 0, 9, 0),
        }});
        json!({"domeggook": {
            "basis": {"no": 12345678, "status": "판매중", "title": "텀블러"},
            "price": {"dome": "1+9850|11+9800|301+9750", "supply": 11490},
            "qty": {"inventory": "100", "domeMoq": "20", "domeUnit": 1, "supplyUnit": 2},
            "deli": {"pay": "선결제", "dome": {"type": "고정배송비", "fee": "4000"},
                     "supply": {"pay": "무료배송", "type": "고정배송비", "fee": 0}},
            "channel": {"dome": "true", "supply": "true"},
            "thumb": {"original": "https://img.example.com/760.jpg"},
            "desc": {"license": {"usable": "true"},
                     "contents": {"item": "<div><img src=\"//img.example.com/d1.jpg\"><img src='data:image/png;base64,AA'></div>"}},
            "selectOpt": select.to_string(),
            "seller": {"id": "s1", "nick": "샘플공급사"}
        }})
    }

    fn view(change: impl Fn(&mut Value)) -> Found {
        let mut v = viewed();
        change(&mut v["domeggook"]);
        item(&Mock::new(move |_| ok(v.clone())), "key", "12345678").unwrap()
    }

    #[test]
    fn reads_a_product_with_options() {
        let f = view(|_| {});
        assert_eq!(
            (f.no.as_str(), f.name.as_str(), f.seller.as_str()),
            ("12345678", "텀블러", "샘플공급사")
        );
        assert_eq!(
            (f.price, f.currency.as_str(), f.moq, f.stock),
            (9800.0, "KRW", 20, Some(100))
        );
        assert_eq!(
            (f.local_fee, f.image_ok, f.sold_out, f.ended),
            (Some(4000.0), Some(true), false, false)
        );
        assert_eq!(
            f.images,
            [
                "https://img.example.com/760.jpg",
                "https://img.example.com/d1.jpg"
            ]
        );
        let options: Vec<_> = f
            .options
            .iter()
            .map(|o| (o.key.as_str(), o.extra, o.stock))
            .collect();
        assert_eq!(
            options,
            [
                ("빨강/L", 0.0, Some(100)),
                ("빨강/XL", 200.0, Some(0)),
                ("노랑/L", 100.0, Some(0))
            ]
        );
    }

    #[test]
    fn reads_a_product_sold_only_by_the_piece() {
        let f = view(|v| v["channel"]["dome"] = json!("false"));
        assert_eq!((f.price, f.moq, f.local_fee), (11490.0, 2, Some(0.0)));
        assert_eq!(f.options.len(), 4);
        assert_eq!(f.options[0].extra, 50.0);
    }

    #[test]
    fn tells_sold_out_from_ended() {
        let f = view(|v| v["qty"]["inventory"] = json!("0"));
        assert_eq!((f.sold_out, f.ended), (true, false));
        let f = view(|v| v["basis"]["status"] = json!("기간종료"));
        assert_eq!((f.sold_out, f.ended), (true, false));
        let f = view(|v| {
            v["basis"]["status"] = json!("판매종료");
            v["selectOpt"] = Value::Null;
            v["desc"]["license"] = json!({"usable": "false"});
        });
        assert_eq!(
            (f.sold_out, f.ended, f.options.len(), f.image_ok),
            (true, true, 0, Some(false))
        );
    }

    #[test]
    fn does_not_trust_the_stock_of_separate_options() {
        let select = json!({"type": "separate", "data": {"00": {"name": "S", "dom": "1", "domPrice": "0", "qty": "0", "hid": "0"}}});
        let f = view(|v| v["selectOpt"] = json!(select.to_string()));
        assert_eq!((f.options[0].stock, f.sold_out), (None, false));
    }

    #[test]
    fn works_out_the_delivery_fee() {
        let fee = |kind: &str, tbl: &str, qty| {
            delivery(
                &json!({"pay": "착불", "dome": {"type": kind, "tbl": tbl}}),
                "supply",
                qty,
            )
        };
        assert_eq!(
            fee("수량별차등", "1+2500|20+2350|40+2100", 25),
            Some(2350.0)
        );
        assert_eq!(fee("수량별비례", "50+2500|100+2000", 50), Some(2500.0));
        assert_eq!(fee("수량별비례", "50+2500|100+2000", 151), Some(6500.0));
        assert_eq!(fee("금액비노출", "", 1), None);
    }

    #[test]
    fn says_why_the_service_refused() {
        let why = |status: u16, code: &str| {
            let body = json!({"errors": {"code": code, "message": "올바른 요청이 아님", "dcode": "X", "dmessage": "<b>값</b>을 확인해 주세요"}});
            item(
                &Mock::new(move |_| Resp {
                    status,
                    ..ok(body.clone())
                }),
                "key",
                "1",
            )
            .unwrap_err()
        };
        assert_eq!(why(200, "20"), Fail::Auth);
        assert_eq!(why(200, "401"), Fail::Auth);
        assert_eq!(why(403, "403"), Fail::Auth);
        assert_eq!(why(200, "40"), Fail::Gone);
        assert_eq!(why(429, "429"), Fail::Rate(180));
        assert_eq!(why(200, "10"), Fail::Said("값 을 확인해 주세요".into()));
        let plain = |status: u16, body: &str| {
            let body = body.as_bytes().to_vec();
            item(
                &Mock::new(move |_| Resp {
                    status,
                    body: body.clone(),
                    ..Resp::default()
                }),
                "key",
                "1",
            )
            .unwrap_err()
        };
        assert_eq!(plain(429, "Too Many Requests"), Fail::Rate(180));
        assert_eq!(plain(500, "<html>"), Fail::Http(500));
        assert_eq!(plain(200, "<html>"), Fail::Bad);
        assert_eq!(plain(0, ""), Fail::Network);
    }
}
