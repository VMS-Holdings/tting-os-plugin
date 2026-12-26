//! Header names and states of files that are not in Korean, by the Korean name the readers look for.
use super::columns::key;

/// `(Korean name, the same column in other files)`. One header may mean two things: `date` is the day of an order and of an inquiry.
#[rustfmt::skip]
const HEADS: &[(&str, &[&str])] = &[
    ("발주번호", &["purchase no", "purchase number", "purchase order", "po number", "po no", "発注番号", "采购单号", "n.º de compra", "n° de commande fournisseur", "nº da compra"]),
    ("주문번호", &["order", "order no", "order number", "order id", "注文番号", "注文id", "受注番号", "订单号", "订单编号", "订单id",
        "n.º de pedido", "número de pedido", "id de pedido", "id del pedido", "pedido", "n° de commande", "numéro de commande", "id de commande", "commande",
        "nº do pedido", "número do pedido", "id do pedido"]),
    ("상품주문번호", &["order item id", "order item no", "order line id", "line id", "line no", "line item id", "transaction id", "明細番号", "注文明細番号", "子订单号", "子订单编号",
        "n.º de línea", "id de línea", "n° de ligne", "id de ligne", "nº do item", "id do item"]),
    ("주문일시", &["order date", "ordered at", "purchase date", "sale date", "created at", "date", "注文日時", "注文日", "购买时间", "下单时间", "订单创建时间", "订单付款时间",
        "fecha de pedido", "fecha del pedido", "fecha", "date de commande", "date de la commande", "data do pedido", "data da compra", "data"]),
    ("날짜", &["date", "inquiry date", "asked at", "received at", "created at", "日付", "日時", "受付日時", "問い合わせ日時", "日期", "时间", "咨询时间", "创建时间", "fecha", "fecha de la consulta", "date de la demande", "data", "data do atendimento"]),
    ("주문상태", &["order status", "status", "financial status", "注文ステータス", "注文状況", "ステータス", "订单状态", "状态", "estado del pedido", "estado", "statut de la commande", "statut", "status do pedido", "situação"]),
    ("상태", &["status", "state", "ステータス", "対応状況", "状态", "estado", "statut", "situação"]),
    ("구매자명", &["buyer", "buyer name", "customer", "customer name", "billing name", "full name", "注文者", "注文者名", "注文者氏名", "購入者", "購入者名", "买家", "买家姓名", "买家昵称", "买家会员名", "客户姓名",
        "cliente", "nombre del cliente", "comprador", "client", "nom du client", "acheteur", "nome do cliente", "nome do comprador"]),
    ("구매자연락처", &["buyer phone", "buyer phone number", "customer phone", "billing phone", "注文者電話番号", "購入者電話番号", "买家电话", "teléfono del cliente", "téléphone du client", "telefone do cliente"]),
    ("이메일", &["email", "e-mail", "email address", "buyer email", "customer email", "メールアドレス", "メール", "邮箱", "电子邮箱", "correo", "correo electrónico", "adresse e-mail", "courriel", "e-mail do cliente"]),
    ("수취인명", &["recipient", "recipient name", "receiver", "ship name", "ship to", "ship to name", "shipping name", "お届け先名", "お届け先氏名", "配送先氏名", "送付先氏名", "受取人", "受取人名", "收件人", "收件人姓名", "收货人", "收货人姓名",
        "destinatario", "nombre del destinatario", "destinataire", "nom du destinataire", "destinatário", "nome do destinatário"]),
    ("연락처", &["phone", "phone number", "tel", "telephone", "mobile", "recipient phone", "ship phone", "ship phone number", "shipping phone", "電話番号", "お届け先電話番号", "配送先電話番号", "电话", "手机", "手机号", "联系电话", "联系手机", "收件人电话", "收货人手机",
        "teléfono", "móvil", "téléphone", "portable", "telefone", "celular"]),
    ("우편번호", &["zip", "zip code", "zipcode", "postal code", "postcode", "ship zip", "ship zipcode", "ship postal code", "shipping zip", "郵便番号", "お届け先郵便番号", "配送先郵便番号", "邮编", "邮政编码", "código postal", "code postal", "cep"]),
    ("주소", &["address", "full address", "ship address", "shipping address", "住所", "お届け先住所", "配送先住所", "地址", "收货地址", "收件地址", "收件人地址", "dirección", "dirección de envío", "adresse", "adresse de livraison", "endereço", "endereço de entrega"]),
    ("주소1", &["address 1", "address line 1", "ship address 1", "ship address line 1", "shipping address 1", "street", "street 1", "shipping street", "dirección 1", "adresse 1", "endereço 1"]),
    ("주소2", &["address 2", "address line 2", "ship address 2", "ship address line 2", "shipping address 2", "street 2", "dirección 2", "adresse 2", "endereço 2"]),
    ("도시", &["city", "ship city", "shipping city", "市区町村", "城市", "ciudad", "localidad", "ville", "cidade"]),
    ("시도", &["state", "province", "region", "ship state", "shipping state", "shipping province", "都道府県", "省", "省份", "provincia", "région", "estado de entrega", "uf"]),
    ("국가", &["country", "ship country", "shipping country", "国", "国家", "país", "pays"]),
    ("배송메모", &["note", "notes", "order note", "order notes", "buyer note", "delivery note", "delivery notes", "delivery instructions", "配送メモ", "備考", "お客様備考", "配送备注", "备注", "买家留言", "nota", "notas", "nota para la entrega",
        "remarque", "note de livraison", "instructions de livraison", "observações", "obs. de entrega"]),
    ("상품번호", &["product no", "product id", "item id", "item number", "listing id", "asin", "商品番号", "商品id", "商品编号", "n.º de producto", "id del producto", "n° de produit", "id du produit", "código do produto", "id do produto"]),
    ("판매자상품코드", &["sku", "item sku", "seller sku", "product code", "lineitem sku", "商品コード", "商品管理番号", "商家编码", "商品编码", "货号", "código de producto", "referencia", "référence", "referência"]),
    ("상품명", &["product", "product name", "product title", "item", "item name", "item title", "lineitem name", "listing title", "商品", "商品名", "商品名称", "商品标题", "宝贝标题", "producto", "nombre de producto", "nombre del producto", "artículo",
        "produit", "nom du produit", "article", "produto", "nome do produto", "artigo"]),
    ("옵션", &["option", "options", "variant", "variants", "variant title", "variation", "variations", "オプション", "バリエーション", "规格", "规格选项", "商品规格", "商品属性", "颜色分类", "variante", "variantes", "opción", "opciones", "opção", "opções", "variação"]),
    ("수량", &["qty", "quantity", "quantity purchased", "lineitem quantity", "数量", "個数", "购买数量", "宝贝数量", "cantidad", "quantité", "quantidade", "qtd"]),
    ("금액", &["amount", "line total", "item total", "item subtotal", "item price", "小計", "金額", "商品金額", "小计", "金额", "importe", "montant", "valor", "valor do item"]),
    ("판매가", &["price", "unit price", "selling price", "lineitem price", "単価", "価格", "販売価格", "单价", "价格", "售价", "precio", "precio unitario", "precio de venta", "prix", "prix unitaire", "prix de vente", "preço", "preço unitário", "preço de venda"]),
    ("결제금액", &["total", "order total", "grand total", "total price", "合計", "合計金額", "注文合計", "总金额", "订单金额", "实付款", "实付金额", "买家实际支付金额", "total del pedido", "total de la commande", "total do pedido"]),
    ("택배사", &["carrier", "carrier name", "courier", "shipping carrier", "shipping company", "配送会社", "配送業者", "運送会社", "物流公司", "快递公司", "transportista", "empresa de transporte", "transporteur", "transportadora"]),
    ("송장번호", &["tracking", "tracking no", "tracking number", "tracking code", "tracking id", "waybill", "waybill number", "送り状番号", "伝票番号", "追跡番号", "お問い合わせ伝票番号", "运单号", "运单号码", "快递单号", "物流单号",
        "n.º de seguimiento", "número de seguimiento", "n° de suivi", "numéro de suivi", "nº de rastreio", "código de rastreio", "código de rastreamento"]),
    ("발송처리일", &["shipped at", "ship date", "shipped date", "date shipped", "fulfilled at", "発送日", "出荷日", "发货时间", "fecha de envío", "date d'expédition", "data de envio"]),
    ("문의번호", &["inquiry no", "inquiry number", "inquiry id", "ticket", "ticket no", "ticket number", "ticket id", "case id", "問い合わせ番号", "咨询编号", "工单号", "n.º de consulta", "n° de demande", "nº do atendimento", "protocolo"]),
    ("제목", &["subject", "title", "件名", "タイトル", "标题", "主题", "asunto", "título", "objet", "sujet", "assunto"]),
    ("문의내용", &["inquiry", "question", "message", "content", "body", "text", "問い合わせ内容", "質問", "内容", "本文", "咨询内容", "问题", "留言", "消息", "consulta", "pregunta", "mensaje", "demande", "message du client", "mensagem", "pergunta"]),
    ("답변내용", &["answer", "reply", "response", "回答", "回答内容", "返信", "返信内容", "回复", "回复内容", "答复", "respuesta", "réponse", "resposta"]),
    ("답변일시", &["answered at", "replied at", "answer date", "回答日時", "返信日時", "回复时间", "fecha de respuesta", "date de réponse", "data da resposta"]),
];

/// The Korean names of a header, when it is one of another language.
pub fn korean(head: &str) -> impl Iterator<Item = String> {
    let head = key(head);
    HEADS.iter().filter(move |(_, w)| !head.is_empty() && w.iter().any(|w| key(w) == head)).map(|(k, _)| key(k))
}

fn any(status: &str, words: &[&str]) -> bool {
    let s = status.to_lowercase();
    words.iter().any(|w| s.contains(w))
}

pub fn canceled(status: &str) -> bool {
    any(status, &["cancel", "refunded", "returned", "voided", "キャンセル", "返品", "返金", "已取消", "已关闭", "交易关闭", "已退款", "reembolsad", "devuelto", "annul", "rembours", "retourn", "devolvid"])
}

pub fn unpaid(status: &str) -> bool {
    any(status, &["unpaid", "not paid", "pending payment", "awaiting payment", "payment pending", "入金待ち", "未入金", "支払い待ち", "待付款", "等待买家付款", "未付款", "pendiente de pago", "sin pagar",
        "attente de paiement", "non payé", "impayé", "aguardando pagamento", "não pago"])
}

pub fn sent(status: &str) -> bool {
    let not = ["not ", "unshipped", "unfulfilled", "partial", "未", "待", "no enviad", "non expéd", "não enviad", "ready"];
    !any(status, &not)
        && any(status, &["shipped", "fulfilled", "delivered", "completed", "発送済", "出荷済", "配達済", "已发货", "已签收", "交易成功", "enviado", "entregado", "expédié", "livré", "entregue"])
}

/// Whether an inquiry is answered, when the text says so.
pub fn answered(state: &str) -> Option<bool> {
    match state.trim().to_lowercase().as_str() {
        "answered" | "closed" | "resolved" | "done" | "solved" | "completed" | "yes" | "対応済み" | "対応済" | "回答済み" | "回答済" | "完了" | "已回复" | "已解决" | "已完成" | "respondida" | "respondido" | "resuelta"
        | "resuelto" | "cerrada" | "cerrado" | "répondu" | "répondue" | "résolu" | "résolue" | "fermé" | "fermée" | "resolvido" | "fechado" | "concluído" => Some(true),
        "open" | "new" | "pending" | "waiting" | "unanswered" | "in progress" | "no" | "未対応" | "未回答" | "対応中" | "未回复" | "待回复" | "处理中" | "pendiente" | "abierta" | "abierto" | "nueva" | "en attente" | "ouvert"
        | "ouverte" | "en cours" | "pendente" | "aberto" | "em andamento" => Some(false),
        _ => None,
    }
}
