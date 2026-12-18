use super::*;

pub(super) fn fixtures() -> BTreeMap<String, Content> {
    let mut contents = BTreeMap::new();
    let mut push = |content: Content| {
        contents.insert(content.id.clone(), content);
    };

    let mut home = Content::fixture(
        "p-home",
        "page",
        "家計の記録",
        format!(
            "# 家計の記録\n\n> 固定費は先に把握する。 — 2026年の目標\n\n毎月の支出を hledger のジャーナルで管理している。\n\n## 買い物ジャーナル\n\n!```hledger|ledger,free||{JOURNAL_ID}\n```\n\n## 今月の残高\n\n固定費の見直しは月1回、日曜日にまとめて行う。\n\n## 固定費の見直し\n\n関連: [[p-goals|2026年の目標]] [[p-receipts|レシート処理]] [[p-fixed|固定費の見直し]]\n"
        ),
    );
    home.kinds = vec!["wiki".to_owned(), "ledger".to_owned()];
    home.tags = vec!["家計".to_owned(), "毎月".to_owned(), "ledger".to_owned()];
    home.created = "2026-10-02".to_owned();
    home.updated_at = 202611221431;
    home.updated_label = "14:31".to_owned();
    push(home);
    let mut demo = Content::fixture(
        "p-demo",
        "page",
        "Markdown 見本",
        "# Markdown 見本\n\n見出し・リスト・表・引用・コード・参照を確認するページ。\n\n## リスト\n\n- 見出し\n- リスト\n- 表\n\n## 表\n\n| 要素 | 状態 |\n|---|---|\n| Markdown | 描画 |\n| transclusion | 展開 |\n\n> 引用は本文から描画する。\n\n## コード\n\n```rust\nfn main() {\n    println!(\"wiki\");\n}\n```\n\n## 参照\n\n![[p-goals]]\n\n![wiki/outline()]\n".to_owned(),
    );
    demo.kinds = vec!["wiki".to_owned(), "reference".to_owned()];
    demo.tags = vec!["見本".to_owned(), "Markdown".to_owned()];
    demo.created = "2026-11-23".to_owned();
    demo.updated_at = 202611231200;
    demo.updated_label = "12:00".to_owned();
    push(demo);

    let mut goals = Content::fixture(
        "p-goals",
        "page",
        "2026年の目標",
        "# 2026年の目標\n\n家計の記録を毎週見直す。\n\n## 固定費\n\n- [[p-home|家計の記録]]\n- [[p-fixed|固定費の見直し]]\n- [[p-review|月次レビュー]]\n- [[p-reading|読書ノート]]\n- [[p-savings|貯金の目標]]\n".to_owned(),
    );
    goals.kinds = vec!["wiki".to_owned(), "ledger".to_owned()];
    goals.tags = vec!["目標".to_owned(), "家計".to_owned()];
    goals.created = "2026-10-03".to_owned();
    goals.updated_at = 202611211800;
    goals.updated_label = "昨日".to_owned();
    push(goals);

    let mut receipts = Content::fixture(
        "p-receipts",
        "page",
        "レシート処理",
        "# レシート処理\n\nレシートは週末にまとめて処理する。\n\n## 支払い方法\n\n- [[p-home|家計の記録]]\n- [[p-fixed|固定費の見直し]]\n- [[p-credit|クレジットカード]]\n- [[p-emoney|電子マネー]]\n- [[p-returns|返品・交換]]\n".to_owned(),
    );
    receipts.kinds = vec!["wiki".to_owned(), "ledger".to_owned()];
    receipts.tags = vec!["レシート".to_owned(), "家計".to_owned()];
    receipts.created = "2026-10-05".to_owned();
    receipts.updated_at = 202611201200;
    receipts.updated_label = "11/20".to_owned();
    push(receipts);

    let mut fixed = Content::fixture(
        "p-fixed",
        "page",
        "固定費の見直し",
        "# 固定費の見直し\n\n毎月の固定費を一覧にする。\n\n## 内訳\n\n- [[p-home|家計の記録]]\n- [[p-goals|2026年の目標]]\n- [[p-electricity|電気代]]\n- [[p-gas|ガス代]]\n- [[p-rent|家賃]]\n- [[p-phone|通信費]]\n- [[p-sub|サブスク]]\n".to_owned(),
    );
    fixed.kinds = vec!["wiki".to_owned(), "ledger".to_owned()];
    fixed.tags = vec!["固定費".to_owned(), "家計".to_owned()];
    fixed.created = "2026-10-06".to_owned();
    fixed.updated_at = 202611191100;
    fixed.updated_label = "11/19".to_owned();
    push(fixed);

    let mut review = Content::fixture(
        "p-review",
        "page",
        "月次レビュー",
        "# 月次レビュー\n\n1か月の支出を振り返り、翌月の予算を決める。\n\n- [[p-home|家計の記録]]\n- [[p-goals|2026年の目標]]\n".to_owned(),
    );
    review.kinds = vec!["wiki".to_owned(), "ledger".to_owned()];
    review.created = "2026-10-10".to_owned();
    review.updated_at = 202611201900;
    review.updated_label = "11/20".to_owned();
    push(review);

    let mut reading = Content::fixture(
        "p-reading",
        "page",
        "読書ノート",
        "# 読書ノート\n\n読んだ本の要点を残す。\n\n## 最近の本\n\n- [[p-goals|2026年の目標]]\n- [[p-rust|Rustのメモ]]\n".to_owned(),
    );
    reading.kinds = vec!["wiki".to_owned(), "note".to_owned()];
    reading.tags = vec!["読書".to_owned()];
    reading.created = "2026-10-12".to_owned();
    reading.updated_at = 202611182000;
    reading.updated_label = "昨日".to_owned();
    push(reading);

    let mut rust = Content::fixture(
        "p-rust",
        "page",
        "Rustのメモ",
        "# Rustのメモ\n\n所有権と借用のメモ。\n\n```rust\nfn main() {\n    let s = String::from(\"hello\");\n    println!(\"{s}\");\n}\n```\n\n- [[p-reading|読書ノート]]\n".to_owned(),
    );
    rust.kinds = vec!["wiki".to_owned(), "code".to_owned()];
    rust.tags = vec!["Rust".to_owned()];
    rust.created = "2026-10-15".to_owned();
    rust.updated_at = 202611171500;
    rust.updated_label = "11/17".to_owned();
    push(rust);

    for (id, title, updated_at, updated_label) in [
        ("p-credit", "クレジットカード", 202611191500, "11/19"),
        ("p-emoney", "電子マネー", 202611171300, "11/17"),
        ("p-returns", "返品・交換", 202611101000, "11/10"),
        ("p-electricity", "電気代", 202611161200, "11/16"),
        ("p-gas", "ガス代", 202611161100, "11/16"),
        ("p-rent", "家賃", 202610281000, "10/28"),
        ("p-phone", "通信費", 202611051000, "11/05"),
        ("p-sub", "サブスク", 202611141000, "11/14"),
        ("p-savings", "貯金の目標", 202610301000, "10/30"),
    ] {
        let parent = if id == "p-credit" || id == "p-emoney" || id == "p-returns" {
            "p-receipts"
        } else if id == "p-savings" {
            "p-goals"
        } else {
            "p-fixed"
        };
        let mut page = Content::fixture(
            id,
            "page",
            title,
            format!(
                "# {title}\n\n{title}のメモ。\n\n- [[{parent}|関連ページ]]\n- [[p-home|家計の記録]]\n"
            ),
        );
        page.kinds = vec!["wiki".to_owned(), "ledger".to_owned()];
        page.created = "2026-10-20".to_owned();
        page.updated_at = updated_at;
        page.updated_label = updated_label.to_owned();
        push(page);
    }

    let mut journal = Content::fixture(
        JOURNAL_ID,
        "snippet",
        "買い物ジャーナル",
        "2026-11-16 * 買い物\n    支出:食費   1,200 JPY\n    資産:現金  -1,200 JPY\n\n2026-11-17 * 電車\n    支出:交通     420 JPY\n    資産:現金    -420 JPY\n".to_owned(),
    );
    journal.format = Some("hledger".to_owned());
    journal.language = Some("ledger".to_owned());
    journal.kinds = vec!["wiki".to_owned(), "ledger".to_owned(), "free".to_owned()];
    journal.updated_at = 202611221431;
    journal.updated_label = "14:31".to_owned();
    push(journal);

    for (id, title, body, kinds, updated_at, updated_label) in [
        (
            BUDGET_ID,
            "予算クエリ",
            "2026-11-01 * 予算\n    支出:食費   30,000 JPY\n",
            vec!["wiki", "ledger"],
            202611181000,
            "11/18",
        ),
        (
            MONTHLY_ID,
            "月次サマリ",
            "2026-10-31 * 集計\n    支出:合計  82,400 JPY\n",
            vec!["wiki", "ledger"],
            202610311000,
            "10/31",
        ),
        (
            CREDIT_ID,
            "カード明細",
            "2026-11-19 * カード\n    支出:通信費  4,200 JPY\n",
            vec!["wiki", "ledger"],
            202611191500,
            "11/19",
        ),
        (
            POWER_ID,
            "電気代",
            "2026-11-16 * 電気\n    支出:電気代  6,800 JPY\n",
            vec!["wiki", "ledger"],
            202611161200,
            "11/16",
        ),
    ] {
        let mut snippet = Content::fixture(id, "snippet", title, body.to_owned());
        snippet.format = Some("hledger".to_owned());
        snippet.language = Some("ledger".to_owned());
        snippet.kinds = kinds.into_iter().map(str::to_owned).collect();
        snippet.updated_at = updated_at;
        snippet.updated_label = updated_label.to_owned();
        push(snippet);
    }

    contents
}

