//! The files shops take: sent orders and new products.
use super::columns::{BY_HAND, courier, key};
use super::{GoodsRow, Out, SentRow};
use crate::sheet::Cell;

/// The columns of Coupang's DeliveryList, for rows whose own file is gone.
const DELIVERY_LIST: [&str; 40] = [
    "번호",
    "묶음배송번호",
    "주문번호",
    "택배사",
    "운송장번호",
    "분리배송 Y/N",
    "분리배송 출고예정일",
    "주문시 출고예정일",
    "출고일(발송일)",
    "주문일",
    "등록상품명",
    "등록옵션명",
    "노출상품명(옵션명)",
    "노출상품ID",
    "옵션ID",
    "최초등록등록상품명/옵션명",
    "업체상품코드",
    "바코드",
    "결제액",
    "배송비구분",
    "배송비",
    "도서산간 추가배송비",
    "구매수(수량)",
    "옵션판매가(판매단가)",
    "구매자",
    "구매자전화번호",
    "수취인이름",
    "수취인전화번호",
    "우편번호",
    "수취인 주소",
    "배송메세지",
    "상품별 추가메시지",
    "주문자 추가메시지",
    "배송완료일",
    "구매확정일자",
    "개인통관번호(PCCC)",
    "통관용수취인전화번호",
    "기타",
    "결제위치",
    "배송유형",
];

/// The product form of Naver: 93 columns, `|` between them, one line for each group of the first row.
const NAVER_FORM: [(&str, &str); 7] = [
    (
        "상품 기본정보",
        "판매자 상품코드|카테고리코드|상품명|상품상태|판매가|단위가격 사용여부|표시용량|표시단위|총용량|부가세|관부가세|재고수량|\
         옵션형태|옵션명|옵션값|옵션가|옵션 재고수량|직접입력 옵션|추가상품명|추가상품값|추가상품가|추가상품 재고수량|대표이미지|\
         추가이미지|상세설명",
    ),
    (
        "상품 주요정보",
        "브랜드|제조사|제조일자|유효일자|원산지코드|수입사|복수원산지여부|원산지 직접입력|미성년자 구매",
    ),
    (
        "배송정보",
        "배송비 템플릿코드|배송방법|택배사코드|배송비유형|기본배송비|배송비 결제방식|조건부무료-\n상품판매가 합계|수량별부과-수량|\
         구간별-\n2구간수량|구간별-\n3구간수량|구간별-\n3구간배송비|구간별-\n추가배송비|반품배송비|교환배송비|지역별 차등 배송비|\
         별도설치비",
    ),
    (
        "상품정보제공고시",
        "상품정보제공고시 템플릿코드|상품정보제공고시\n품명|상품정보제공고시\n모델명|상품정보제공고시\n인증허가사항|\
         상품정보제공고시\n제조자",
    ),
    (
        "A/S, 특이사항",
        "A/S 템플릿코드|A/S 전화번호|A/S 안내|판매자특이사항",
    ),
    (
        "할인/혜택정보",
        "즉시할인 값\n(기본할인)|즉시할인 단위\n(기본할인)|모바일\n즉시할인 값|모바일\n즉시할인 단위|복수구매할인\n조건 값|\
         복수구매할인\n조건 단위|복수구매할인\n값|복수구매할인\n단위|상품구매시 포인트\n지급 값|상품구매시 포인트\n지급 단위|\
         텍스트리뷰 작성시\n지급 포인트|포토/동영상 리뷰 작성시\n지급 포인트|한달사용 텍스트리뷰\n작성시 지급 포인트|\
         한달사용\n포토/동영상리뷰 작성시 지급 포인트|알림받기동의 고객 리뷰 작성 시 지급 포인트|무이자\n할부 개월|사은품",
    ),
    (
        "기타 정보",
        "판매자바코드|구매평 노출여부|구매평\n비노출사유|알림받기 동의 고객 전용 여부|ISBN|ISSN|독립출판|출간일|출판사|글작가|\
         그림작가|번역자명|문화비 소득공제|사이즈\n상품군|사이즈\n사이즈명|사이즈\n상세 사이즈|사이즈 \n모델명",
    ),
];

fn text(s: impl Into<String>) -> Cell {
    Cell::Text(s.into())
}

fn head(names: &[&str]) -> Vec<String> {
    names.iter().map(ToString::to_string).collect()
}

/// The invoice number as shops take it.
fn number(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect()
}

fn raw<'a>(r: &'a SentRow, names: &[&str]) -> &'a str {
    let known = |n: &str| {
        r.raw
            .iter()
            .find(|(h, v)| key(h) == key(n) && !v.is_empty())
    };
    names.iter().find_map(|n| known(n)).map_or("", |(_, v)| v)
}

/// What the files of a shop without its own form say, with their text keys.
const WORDS: [(&str, &str); 19] = [
    ("주문번호", "sheet.ship.order_no"),
    ("상품주문번호", "sheet.col.line_no"),
    ("택배사", "sheet.col.courier"),
    ("송장번호", "sheet.col.track"),
    ("상품번호", "sheet.buy.offer_no"),
    ("상품명", "sheet.buy.name"),
    ("옵션", "sheet.buy.option"),
    ("판매가", "sheet.col.price"),
    ("재고수량", "sheet.col.stock"),
    ("판매자 상품코드", "sheet.col.sku"),
    ("대표이미지", "sheet.col.image"),
    ("추가이미지", "sheet.col.images"),
    ("상세설명", "sheet.col.detail"),
    ("브랜드", "sheet.col.brand"),
    ("원산지", "sheet.col.origin"),
    ("배송비", "sheet.col.ship_fee"),
    ("판매상태", "sheet.col.state"),
    ("판매중", "sheet.col.on"),
    ("판매중지", "sheet.col.out"),
];

impl Out {
    /// In the words of the app's language, for a shop whose form is not fixed.
    pub fn told(mut self, kind: &str, sheet: &str, t: impl Fn(&str) -> String) -> Self {
        if kind != "sheet" {
            return self;
        }
        let say = |s: &mut String| {
            if let Some((_, k)) = WORDS.iter().find(|(w, _)| w == s) {
                *s = t(k);
            }
        };
        let state = self.head.iter().position(|h| h == "판매상태");
        for row in &mut self.rows {
            if let Some(Cell::Text(s)) = state.and_then(|n| row.get_mut(n)) {
                say(s);
            }
        }
        self.head.iter_mut().for_each(say);
        self.sheet = t(sheet);
        self
    }
}

/// The file a shop takes for sent orders.
pub fn sent_file(kind: &str, rows: &[SentRow]) -> Out {
    match kind {
        "naver" => Out {
            sheet: "발송처리".into(),
            head: head(&["상품주문번호", "배송방법", "택배사", "송장번호"]),
            rows: rows.iter().map(naver_sent).collect(),
        },
        "coupang" => coupang_sent(rows),
        _ => Out {
            sheet: "발송처리".into(),
            head: head(&["주문번호", "상품주문번호", "택배사", "송장번호"]),
            rows: rows
                .iter()
                .map(|r| {
                    let line = raw(r, &["상품주문번호", "품목별 주문번호", "주문상품고유번호"]);
                    // Without its row there is no telling whether the shop knows the key.
                    let line = if r.raw.is_empty() { &r.line_ext } else { line };
                    [&r.order_no, line, &courier(&r.courier), &number(&r.number)]
                        .map(text)
                        .to_vec()
                })
                .collect(),
        },
    }
}

fn naver_sent(r: &SentRow) -> Vec<Cell> {
    let by = courier(&r.courier);
    if by == BY_HAND {
        return [r.line_ext.as_str(), "직접전달", "", ""].map(text).to_vec();
    }
    [
        r.line_ext.as_str(),
        "택배,등기,소포",
        &by,
        &number(&r.number),
    ]
    .map(text)
    .to_vec()
}

fn coupang_sent(rows: &[SentRow]) -> Out {
    let mut names: Vec<String> = vec![];
    for (h, _) in rows.iter().flat_map(|r| &r.raw) {
        if !names.contains(h) {
            names.push(h.clone());
        }
    }
    if names.is_empty() {
        names = head(&DELIVERY_LIST);
    }
    for need in ["주문번호", "택배사", "운송장번호", "옵션ID"] {
        if !names.iter().any(|h| key(h) == key(need)) {
            names.push(need.into());
        }
    }
    let row = |r: &SentRow| {
        let by = match courier(&r.courier).as_str() {
            "CJ대한통운" => "CJ 대한통운".to_string(),
            "우체국택배" => "우체국".to_string(),
            BY_HAND => "업체직송".to_string(),
            other => other.to_string(),
        };
        let option = r
            .line_ext
            .strip_prefix(&r.order_no)
            .unwrap_or("")
            .trim_start_matches('-');
        let cell = |h: &String| match key(h).as_str() {
            "택배사" => by.clone(),
            "운송장번호" => number(&r.number),
            "주문번호" if !r.order_no.is_empty() => r.order_no.clone(),
            "옵션id" if r.raw.is_empty() => option.split('-').next().unwrap_or("").to_string(),
            _ => r
                .raw
                .iter()
                .find(|(n, _)| n == h)
                .map(|(_, v)| v.clone())
                .unwrap_or_default(),
        };
        names.iter().map(|h| text(cell(h))).collect()
    };
    let rows = rows.iter().map(row).collect();
    Out {
        sheet: "Delivery".into(),
        head: names,
        rows,
    }
}

/// The file a shop takes for new products. Naver's form only takes new ones, so a list with a product
/// that is already there, and every other shop, gets a table to copy from: one row for each option.
pub fn goods_file(kind: &str, rows: &[GoodsRow]) -> Out {
    if kind == "naver" && rows.iter().all(|r| r.ext_id.is_empty()) {
        return naver_form(rows);
    }
    let names = if kind == "coupang" {
        [
            "등록상품명",
            "구매옵션값1",
            "판매가격",
            "재고수량",
            "업체상품코드",
        ]
    } else {
        ["상품명", "옵션", "판매가", "재고수량", "판매자 상품코드"]
    };
    let more = [
        "대표이미지",
        "추가이미지",
        "상세설명",
        "브랜드",
        "원산지",
        "배송비",
        "판매상태",
    ];
    Out {
        sheet: "상품".into(),
        head: head(&[&["상품번호"], &names[..], &more].concat()),
        rows: rows.iter().flat_map(plain_rows).collect(),
    }
}

/// One of `GoodsRow::options`.
type Choice = (String, String, f64, i64);

/// Options that are options: one without a name stands for the product itself.
fn options(g: &GoodsRow) -> Vec<&Choice> {
    g.options
        .iter()
        .filter(|o| !o.0.trim().is_empty())
        .collect()
}

fn code(g: &GoodsRow) -> &str {
    let only = g
        .options
        .first()
        .filter(|_| g.code.is_empty() && g.options.len() == 1);
    only.map_or(&g.code, |o| &o.1)
}

fn images(g: &GoodsRow) -> (String, String) {
    let more: Vec<&str> = g
        .images
        .iter()
        .skip(1)
        .take(9)
        .map(String::as_str)
        .collect();
    (
        g.images.first().cloned().unwrap_or_default(),
        more.join("\n"),
    )
}

fn plain_rows(g: &GoodsRow) -> Vec<Vec<Cell>> {
    let (main, more) = images(g);
    let row = |option: &str, sku: &str, price: f64, stock: i64| {
        vec![
            text(&g.ext_id),
            text(&g.name),
            text(option),
            Cell::Number(price),
            Cell::Number(stock as f64),
            text(sku),
            text(&main),
            text(&more),
            text(&g.html),
            text(&g.brand),
            text(&g.origin),
            Cell::Number(g.ship_fee),
            text(if g.on_sale {
                "판매중"
            } else {
                "판매중지"
            }),
        ]
    };
    let options = options(g);
    if options.is_empty() {
        return vec![row("", code(g), g.price, g.stock)];
    }
    let sku = |s: &str| {
        if s.is_empty() {
            g.code.clone()
        } else {
            s.to_string()
        }
    };
    options
        .iter()
        .map(|(name, s, extra, stock)| row(name, &sku(s), g.price + extra, *stock))
        .collect()
}

/// The form has two header rows. Its category, origin code, product notice and after-sales columns stay empty:
/// only the seller knows them.
fn naver_form(rows: &[GoodsRow]) -> Out {
    let mut groups = vec![];
    let mut names = vec![];
    for (group, columns) in NAVER_FORM {
        for (i, name) in columns.split('|').enumerate() {
            groups.push(if i == 0 {
                group.to_string()
            } else {
                String::new()
            });
            names.push(name);
        }
    }
    let row = |g: &GoodsRow| {
        let filled = naver_goods(g);
        let cell = |n: &&str| {
            filled
                .iter()
                .find(|(h, _)| h == n)
                .map_or(text(""), |(_, c)| c.clone())
        };
        names.iter().map(cell).collect::<Vec<_>>()
    };
    let labels = names.iter().map(|n| text(*n)).collect();
    Out {
        sheet: "일괄등록".into(),
        head: groups,
        rows: std::iter::once(labels)
            .chain(rows.iter().map(row))
            .collect(),
    }
}

fn naver_goods(g: &GoodsRow) -> Vec<(&'static str, Cell)> {
    let (main, more) = images(g);
    let mut out = vec![
        ("판매자 상품코드", text(code(g))),
        ("상품명", text(&g.name)),
        ("판매가", Cell::Number(g.price)),
        ("재고수량", Cell::Number(g.stock as f64)),
        ("대표이미지", text(main)),
        ("추가이미지", text(more)),
        ("상세설명", text(&g.html)),
        ("브랜드", text(&g.brand)),
        ("원산지 직접입력", text(&g.origin)),
        ("배송방법", text("택배, 소포, 등기")),
        (
            "배송비유형",
            text(if g.ship_fee > 0.0 { "유료" } else { "무료" }),
        ),
        ("기본배송비", Cell::Number(g.ship_fee)),
    ];
    if g.ship_fee > 0.0 {
        out.push(("배송비 결제방식", text("선결제")));
    }
    let options = options(g);
    if !options.is_empty() {
        // Commas separate the values, so a value cannot hold one.
        let list = |f: &dyn Fn(&Choice) -> String| {
            text(options.iter().map(|o| f(o)).collect::<Vec<_>>().join(","))
        };
        out.extend([
            ("옵션형태", text("조합형")),
            ("옵션명", text("옵션")),
            (
                "옵션값",
                list(&|o| o.0.replace(',', " ").trim().to_string()),
            ),
            ("옵션가", list(&|o| o.2.to_string())),
            ("옵션 재고수량", list(&|o| o.3.to_string())),
        ]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(rows: &[Vec<Cell>]) -> Vec<Vec<String>> {
        let cell = |c: &Cell| match c {
            Cell::Text(s) => s.clone(),
            Cell::Number(n) => format!("#{n}"),
        };
        rows.iter().map(|r| r.iter().map(cell).collect()).collect()
    }

    fn sent(line: &str, by: &str, number: &str, raw: &[(&str, &str)]) -> SentRow {
        SentRow {
            order_no: "13000000000001".into(),
            line_ext: line.into(),
            courier: by.into(),
            number: number.into(),
            raw: raw
                .iter()
                .map(|(h, v)| (h.to_string(), v.to_string()))
                .collect(),
        }
    }

    #[test]
    fn makes_naver_sent_files() {
        let out = sent_file(
            "naver",
            &[
                sent("2026122600000011", "cj 대한통운", "6880-0000-0001", &[]),
                sent("2026122600000012", "우체국", "6000000000001", &[]),
                sent("2026122600000013", "직접 배송", "없음", &[]),
            ],
        );
        assert_eq!(out.sheet, "발송처리");
        assert_eq!(out.head, ["상품주문번호", "배송방법", "택배사", "송장번호"]);
        let want = [
            [
                "2026122600000011",
                "택배,등기,소포",
                "CJ대한통운",
                "688000000001",
            ],
            [
                "2026122600000012",
                "택배,등기,소포",
                "우체국택배",
                "6000000000001",
            ],
            ["2026122600000013", "직접전달", "", ""],
        ];
        assert_eq!(plain(&out.rows), want);
    }

    #[test]
    fn fills_the_coupang_file_it_came_from() {
        let raw = [
            ("번호", "1"),
            ("묶음배송번호", "700000001"),
            ("주문번호", "13000000000001"),
            ("택배사", ""),
            ("운송장번호", ""),
            ("결제액", "14200"),
        ];
        let rows = [
            sent(
                "13000000000001-90000000001",
                "CJ대한통운",
                "6880 0000 0001",
                &raw,
            ),
            sent(
                "13000000000001-90000000002-2",
                "우체국택배",
                "6000000000001",
                &[],
            ),
        ];
        let out = sent_file("coupang", &rows);
        assert_eq!(out.sheet, "Delivery");
        assert_eq!(
            out.head,
            [
                "번호",
                "묶음배송번호",
                "주문번호",
                "택배사",
                "운송장번호",
                "결제액",
                "옵션ID"
            ]
        );
        let want = [
            [
                "1",
                "700000001",
                "13000000000001",
                "CJ 대한통운",
                "688000000001",
                "14200",
                "",
            ],
            [
                "",
                "",
                "13000000000001",
                "우체국",
                "6000000000001",
                "",
                "90000000002",
            ],
        ];
        assert_eq!(plain(&out.rows), want);
        let out = sent_file("coupang", &rows[1..]);
        assert_eq!(out.head, DELIVERY_LIST);
        assert_eq!(plain(&out.rows)[0][14], "90000000002");
    }

    #[test]
    fn makes_a_plain_sent_file_for_other_shops() {
        let rows = [
            sent(
                "A-1-01",
                "로젠",
                "300-0000-0001",
                &[("품목별 주문번호", "A-1-01")],
            ),
            sent(
                "A-1-0f3c",
                "롯데(현대)택배",
                "250000000001",
                &[("상품명", "컵")],
            ),
        ];
        let out = sent_file("sheet", &rows);
        assert_eq!(out.head, ["주문번호", "상품주문번호", "택배사", "송장번호"]);
        let want = [
            ["13000000000001", "A-1-01", "로젠택배", "30000000001"],
            ["13000000000001", "", "롯데택배", "250000000001"],
        ];
        assert_eq!(plain(&out.rows), want);
    }

    fn mug() -> GoodsRow {
        GoodsRow {
            code: "MUG".into(),
            name: "머그컵".into(),
            html: "<p>컵</p>".into(),
            price: 14200.0,
            stock: 8,
            on_sale: true,
            brand: "가온".into(),
            origin: "중국".into(),
            images: (0..12)
                .map(|i| format!("https://example.com/{i}.jpg"))
                .collect(),
            ship_fee: 3000.0,
            options: vec![
                ("흰색, 대".into(), "MUG-W".into(), 0.0, 5),
                ("검정".into(), "MUG-B".into(), 1000.0, 3),
            ],
            ..GoodsRow::default()
        }
    }

    #[test]
    fn makes_the_naver_form() {
        let simple = GoodsRow {
            ship_fee: 0.0,
            code: String::new(),
            options: vec![(String::new(), "DISH".into(), 0.0, 1)],
            ..mug()
        };
        let out = goods_file("naver", &[mug(), simple]);
        let rows = plain(&out.rows);
        assert_eq!(
            (out.sheet.as_str(), out.head.len(), rows[0].len()),
            ("일괄등록", 93, 93)
        );
        assert_eq!(
            (out.head[0].as_str(), out.head[25].as_str()),
            ("상품 기본정보", "상품 주요정보")
        );
        for (name, _) in naver_goods(&mug()) {
            assert!(rows[0].iter().any(|h| h == name), "{name}");
        }
        let cell = |r: usize, name: &str| {
            rows[r][rows[0].iter().position(|h| h == name).unwrap()].as_str()
        };
        for (name, want) in [
            ("판매자 상품코드", "MUG"),
            ("카테고리코드", ""),
            ("판매가", "#14200"),
            ("옵션형태", "조합형"),
            ("옵션값", "흰색  대,검정"),
            ("옵션가", "0,1000"),
            ("옵션 재고수량", "5,3"),
            ("대표이미지", "https://example.com/0.jpg"),
            ("원산지코드", ""),
            ("배송비유형", "유료"),
        ] {
            assert_eq!(cell(1, name), want, "{name}");
        }
        assert_eq!(cell(1, "추가이미지").lines().count(), 9);
        assert_eq!(
            (
                cell(2, "판매자 상품코드"),
                cell(2, "옵션형태"),
                cell(2, "배송비유형")
            ),
            ("DISH", "", "무료")
        );
    }

    #[test]
    fn makes_a_table_to_copy_from() {
        let known = GoodsRow {
            ext_id: "9000000001".into(),
            on_sale: false,
            ..mug()
        };
        let naver = goods_file("naver", std::slice::from_ref(&known));
        assert_eq!(naver.head[..4], ["상품번호", "상품명", "옵션", "판매가"]);
        let rows = plain(&naver.rows);
        assert_eq!(
            rows[1][..6],
            ["9000000001", "머그컵", "검정", "#15200", "#3", "MUG-B"]
        );
        assert_eq!(rows[1][12], "판매중지");
        let coupang = goods_file(
            "coupang",
            &[
                mug(),
                GoodsRow {
                    options: vec![],
                    ..mug()
                },
            ],
        );
        assert_eq!(
            coupang.head[1..4],
            ["등록상품명", "구매옵션값1", "판매가격"]
        );
        let rows = plain(&coupang.rows);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2][1..6], ["머그컵", "", "#14200", "#8", "MUG"]);
        assert!(rows.iter().all(|r| r.len() == coupang.head.len()));
    }
}
