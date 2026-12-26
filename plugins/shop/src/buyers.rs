//! Buyers: who bought, how often, and which two are one person. Contacts are masked unless a person asks for one.
use crate::app::App;
use crate::db;
use crate::link::Person;
use crate::pool::Pool;
use crate::rpc::{Out, Rpc, must, s, user};
use crate::sell;
use crate::util::{ago, clip, digits, local, new_id, now, today};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

pub const METHODS: &[&str] = &["list", "one", "same", "note", "merge", "not_same", "contact"];

pub fn mask_name(name: &str) -> String {
    let c: Vec<char> = name.trim().chars().collect();
    match c.len() {
        0 => String::new(),
        1 => "*".into(),
        2 => format!("{}*", c[0]),
        n => {
            // A name with spaces keeps the first letter of each part.
            if name.contains(' ') {
                return name.split_whitespace().map(|p| format!("{}***", p.chars().next().unwrap_or('*'))).collect::<Vec<_>>().join(" ");
            }
            format!("{}{}{}", c[0], "*".repeat(n - 2), c[n - 1])
        }
    }
}

pub fn mask_tel(tel: &str) -> String {
    let d = digits(tel);
    if d.len() < 7 {
        return if tel.is_empty() { String::new() } else { "****".into() };
    }
    format!("{}-****-{}", &d[..3], &d[d.len() - 4..])
}

fn mask_email(email: &str) -> String {
    match email.split_once('@') {
        Some((a, b)) => format!("{}***@{b}", a.chars().next().unwrap_or('*')),
        None => String::new(),
    }
}

/// The buyer of an order. The same person in the same shop is one buyer; in another shop a person decides.
pub fn find_or_add(c: &Connection, ch: &str, who: &Person, at: &str) -> Out<String> {
    let tel = digits(&who.tel);
    let mut keys: Vec<(String, String)> = vec![];
    if !who.ext_id.is_empty() {
        keys.push((ch.to_string(), who.ext_id.clone()));
    }
    // Shops hand out relay numbers (050…) that belong to nobody for long.
    if tel.len() >= 9 && !tel.starts_with("050") && !who.name.is_empty() {
        keys.push((format!("{ch}:tel"), format!("{tel}:{}", who.name.trim())));
    }
    if who.email.contains('@') {
        keys.push((format!("{ch}:email"), who.email.trim().to_lowercase()));
    }
    let mut id = None;
    for (kind, value) in &keys {
        id = db::one(c, "SELECT buyer_id FROM buyer_keys WHERE kind = ?1 AND value = ?2", (kind, value), |r| r.get::<_, String>(0))?;
        if id.is_some() {
            break;
        }
    }
    let id = match id {
        Some(id) => {
            c.execute(
                "UPDATE buyers SET last_at = max(last_at, ?2), first_at = min(first_at, ?2), name = CASE WHEN ?3 = '' THEN name ELSE ?3 END,
                   tel = CASE WHEN ?4 = '' THEN tel ELSE ?4 END, email = CASE WHEN ?5 = '' THEN email ELSE ?5 END, erased_at = NULL WHERE id = ?1",
                (&id, at, clip(&who.name, 120), who.tel.trim(), who.email.trim()),
            )?;
            id
        }
        None => {
            let id = new_id();
            c.execute(
                "INSERT INTO buyers (id, no, name, tel, email, first_at, last_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                (&id, db::next_no(c, "C", 4)?, clip(&who.name, 120), who.tel.trim(), who.email.trim(), at),
            )?;
            id
        }
    };
    for (kind, value) in keys {
        c.execute("INSERT INTO buyer_keys (kind, value, buyer_id) VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING", (kind, value, &id))?;
    }
    Ok(id)
}

/// The one buyer a contact belongs to, for joining an inquiry to a person.
pub fn by_contact(c: &Connection, who: &Person) -> rusqlite::Result<Option<String>> {
    let (tel, email) = (digits(&who.tel), who.email.trim().to_lowercase());
    if tel.len() < 9 && !email.contains('@') {
        return Ok(None);
    }
    let found: Vec<String> = db::all(c, "SELECT id, tel, email FROM buyers WHERE erased_at IS NULL ORDER BY last_at DESC", [], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
    })?
    .into_iter()
    .filter(|(_, t, e)| (tel.len() >= 9 && digits(t) == tel) || (email.contains('@') && e.to_lowercase() == email))
    .map(|x| x.0)
    .collect();
    Ok(found.into_iter().next())
}

struct Buyer {
    id: String,
    no: String,
    name: String,
    tel: String,
    email: String,
    note: String,
    first: String,
    last: String,
    erased: bool,
    channels: Vec<String>,
    count: i64,
    spent: f64,
    asks: i64,
}

fn group(b: &Buyer) -> &'static str {
    if b.last < ago(chrono::Duration::days(60)) {
        "away"
    } else if b.count > 1 {
        "again"
    } else {
        "first"
    }
}

fn load(c: &Connection) -> rusqlite::Result<Vec<Buyer>> {
    let mut sums: HashMap<String, (HashSet<String>, f64)> = HashMap::new();
    for (id, order, amount) in db::all(
        c,
        "SELECT o.buyer_id, o.id, sum(l.amount) FROM orders o JOIN order_lines l ON l.order_id = o.id WHERE l.state <> 'cancel' GROUP BY o.id",
        [],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)?)),
    )? {
        let s = sums.entry(id).or_default();
        s.0.insert(order);
        s.1 += amount;
    }
    let mut chans: HashMap<String, Vec<String>> = HashMap::new();
    for (id, ch) in db::all(c, "SELECT DISTINCT buyer_id, channel_id FROM orders", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        chans.entry(id).or_default().push(ch);
    }
    let asks: HashMap<String, i64> =
        db::all(c, "SELECT buyer_id, count(*) FROM inquiries WHERE buyer_id IS NOT NULL GROUP BY 1", [], |r| Ok((r.get(0)?, r.get(1)?)))?.into_iter().collect();
    db::all(c, "SELECT id, no, name, tel, email, note, first_at, last_at, erased_at IS NOT NULL FROM buyers ORDER BY last_at DESC", [], |r| {
        let id: String = r.get(0)?;
        let (orders, spent) = sums.remove(&id).unwrap_or_default();
        Ok(Buyer {
            channels: chans.remove(&id).unwrap_or_default(),
            count: orders.len() as i64,
            spent,
            asks: asks.get(&id).copied().unwrap_or(0),
            id,
            no: r.get(1)?,
            name: r.get(2)?,
            tel: r.get(3)?,
            email: r.get(4)?,
            note: r.get(5)?,
            first: r.get(6)?,
            last: r.get(7)?,
            erased: r.get(8)?,
        })
    })
}

fn row(b: &Buyer) -> Value {
    json!({ "id": b.id, "no": b.no, "name": mask_name(&b.name), "tel": mask_tel(&b.tel), "email": mask_email(&b.email), "tail": digits(&b.tel).chars().rev().take(4).collect::<Vec<_>>().iter().rev().collect::<String>(),
        "note": b.note, "first": local(&b.first)[..10].to_string(), "last": local(&b.last)[..10].to_string(), "erased": b.erased, "channels": b.channels, "count": b.count, "spent": b.spent, "asks": b.asks, "group": group(b) })
}

pub fn list(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    Ok(load(c)?.iter().map(row).collect())
}

/// Two buyers with the same name and number, or the same email, that nobody told apart yet.
fn pairs(list: &[Buyer], apart: &HashSet<(String, String)>) -> Vec<(usize, usize, Vec<&'static str>)> {
    let mut found: BTreeMap<(usize, usize), Vec<&'static str>> = BTreeMap::new();
    for by in ["tel", "email"] {
        let mut seen: HashMap<String, Vec<usize>> = HashMap::new();
        for (n, b) in list.iter().enumerate().filter(|(_, b)| !b.erased) {
            let key = if by == "tel" {
                Some(digits(&b.tel)).filter(|t| t.len() >= 9 && !t.starts_with("050")).map(|t| format!("{t}:{}", b.name.trim()))
            } else {
                Some(b.email.trim().to_lowercase()).filter(|e| e.contains('@'))
            };
            if let Some(k) = key {
                seen.entry(k).or_default().push(n);
            }
        }
        for group in seen.values().filter(|g| g.len() > 1) {
            for w in group.windows(2) {
                let key = (w[0].min(w[1]), w[0].max(w[1]));
                let what = found.entry(key).or_default();
                if by == "tel" {
                    what.extend(["name", "tel"]);
                } else {
                    what.push("email");
                }
            }
        }
    }
    found
        .into_iter()
        .filter(|((a, b), _)| {
            let (a, b) = (&list[*a].id, &list[*b].id);
            !apart.contains(&(a.min(b).clone(), a.max(b).clone()))
        })
        .map(|((a, b), by)| (a, b, by))
        .collect()
}

fn apart(c: &Connection) -> rusqlite::Result<HashSet<(String, String)>> {
    Ok(db::all(c, "SELECT a, b FROM not_same", [], |r| Ok((r.get(0)?, r.get(1)?)))?.into_iter().collect())
}

pub fn pairs_count(app: &App) -> Out<usize> {
    let c = app.db()?;
    Ok(count(&c)?)
}

pub fn count(c: &Connection) -> rusqlite::Result<usize> {
    Ok(pairs(&load(c)?, &apart(c)?).len())
}

fn merge(app: &App, args: &Value) -> Rpc {
    let (keep, gone) = (must(args, "keep")?, must(args, "gone")?);
    if keep == gone {
        return Err(user("error.failed"));
    }
    let mut c = app.db()?;
    let tx = c.transaction()?;
    let (first, last, note, tel, email): (String, String, String, String, String) =
        db::one(&tx, "SELECT first_at, last_at, note, tel, email FROM buyers WHERE id = ?1", [&gone], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
            .ok_or_else(|| user("error.gone"))?;
    for t in ["orders", "inquiries", "buyer_keys"] {
        tx.execute(&format!("UPDATE {t} SET buyer_id = ?1 WHERE buyer_id = ?2"), (&keep, &gone))?;
    }
    tx.execute(
        "UPDATE buyers SET first_at = min(first_at, ?2), last_at = max(last_at, ?3), note = trim(note || CASE WHEN note <> '' AND ?4 <> '' THEN ' / ' ELSE '' END || ?4),
           tel = CASE WHEN tel = '' THEN ?5 ELSE tel END, email = CASE WHEN email = '' THEN ?6 ELSE email END WHERE id = ?1",
        (&keep, first, last, note, tel, email),
    )?;
    tx.execute("DELETE FROM not_same WHERE a = ?1 OR b = ?1", [&gone])?;
    tx.execute("DELETE FROM buyers WHERE id = ?1", [&gone])?;
    tx.commit()?;
    Ok(Value::Null)
}

/// Removes contacts and addresses of people whose last order is older than the kept years. Orders stay.
pub fn erase_old(app: &App) -> Out<usize> {
    let mut c = app.db()?;
    let years = db::setting(&c, "keep")?["years"].as_i64().unwrap_or(5).clamp(1, 10);
    let limit = ago(chrono::Duration::days(years * 365 + years / 4));
    let tx = c.transaction()?;
    let old = db::all(&tx, "SELECT id FROM buyers WHERE erased_at IS NULL AND last_at < ?1", [&limit], |r| r.get::<_, String>(0))?;
    for id in &old {
        tx.execute("UPDATE buyers SET name = '', tel = '', email = '', note = '', erased_at = ?2 WHERE id = ?1", (id, now()))?;
        tx.execute("DELETE FROM buyer_keys WHERE buyer_id = ?1", [id])?;
        tx.execute("UPDATE order_lines SET raw = '[]' WHERE order_id IN (SELECT id FROM orders WHERE buyer_id = ?1)", [id])?;
        tx.execute("UPDATE orders SET to_name = '', to_tel = '', zip = '', address = '', memo = '' WHERE buyer_id = ?1", [id])?;
        tx.execute("UPDATE inquiries SET who_name = '', who_tel = '', who_email = '' WHERE buyer_id = ?1", [id])?;
    }
    tx.execute("UPDATE inquiries SET who_name = '', who_tel = '', who_email = '' WHERE at < ?1", [&limit])?;
    tx.commit()?;
    Ok(old.len())
}

pub fn call(app: &Arc<App>, method: &str, args: &Value) -> Rpc {
    let c = app.db()?;
    match method {
        "list" => Ok(json!(list(&c)?)),
        "one" => {
            let id = must(args, "id")?;
            let all = load(&c)?;
            let b = all.iter().find(|b| b.id == id).ok_or_else(|| user("error.gone"))?;
            let pool = Pool::load(&c, app.fx(&c)?)?;
            let asks = db::all(
                &c,
                "SELECT i.id, i.kind, i.at, i.state, coalesce((SELECT text FROM inquiry_messages m WHERE m.inquiry_id = i.id AND m.me = 0 ORDER BY m.at DESC LIMIT 1), '')
                 FROM inquiries i WHERE i.buyer_id = ?1 ORDER BY i.at DESC LIMIT 50",
                [&id],
                |r| Ok(json!({ "id": r.get::<_, String>(0)?, "kind": r.get::<_, String>(1)?, "at": local(&r.get::<_, String>(2)?), "state": r.get::<_, String>(3)?, "text": clip(&r.get::<_, String>(4)?, 300) })),
            )?;
            Ok(json!({ "buyer": row(b), "orders": sell::order_rows(&c, &pool, "2000-01-01", &today(), Some(&id))?, "inquiries": asks }))
        }
        "same" => {
            let all = load(&c)?;
            Ok(json!(
                pairs(&all, &apart(&c)?)
                    .into_iter()
                    .map(|(a, b, by)| json!({ "id": format!("{}:{}", all[a].id, all[b].id), "a": row(&all[a]), "b": row(&all[b]), "by": by }))
                    .collect::<Vec<_>>()
            ))
        }
        "note" => {
            c.execute("UPDATE buyers SET note = ?2 WHERE id = ?1", (must(args, "id")?, clip(&s(args, "note"), 1000)))?;
            Ok(Value::Null)
        }
        "merge" => merge(app, args),
        "not_same" => {
            let (a, b) = (must(args, "a")?, must(args, "b")?);
            c.execute("INSERT INTO not_same (a, b) VALUES (?1, ?2) ON CONFLICT DO NOTHING", (a.clone().min(b.clone()), a.max(b)))?;
            Ok(Value::Null)
        }
        _ => {
            db::one(&c, "SELECT name, tel, email FROM buyers WHERE id = ?1", [must(args, "id")?], |r| {
                Ok(json!({ "name": r.get::<_, String>(0)?, "tel": r.get::<_, String>(1)?, "email": r.get::<_, String>(2)? }))
            })?
            .ok_or_else(|| user("error.gone"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_names_and_numbers() {
        assert_eq!(mask_name("한지우"), "한*우");
        assert_eq!(mask_name("오린"), "오*");
        assert_eq!(mask_name("Jane Doe"), "J*** D***");
        assert_eq!(mask_tel("010-0000-1204"), "010-****-1204");
        assert_eq!(mask_email("jiwoo@example.com"), "j***@example.com");
    }
}
