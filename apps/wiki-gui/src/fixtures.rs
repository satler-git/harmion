use super::*;

/// Non-embed fenced code blocks in a page body, with their info string and text.
pub(super) fn extract_fences(body: &str) -> Vec<(String, String)> {
    let mut blocks = Vec::new();
    let mut current: Option<(String, Vec<String>)> = None;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if let Some((language, lines)) = current.as_mut() {
            if trimmed.starts_with("```") {
                blocks.push((language.clone(), lines.join("\n")));
                current = None;
            } else {
                lines.push(line.to_owned());
            }
            continue;
        }
        if trimmed.starts_with("```") && !trimmed.starts_with("!```") {
            let info = trimmed.trim_start_matches('`').trim();
            let language = info.split('|').next().unwrap_or("text").trim().to_owned();
            current = Some((language, Vec::new()));
        }
    }
    blocks
}
pub(super) fn excerpt(body: &str) -> String {
    excerpt_of(body)
}

pub(super) fn fixture_summaries() -> Vec<Summary> {
    let mut items = Vec::new();
    let mut page = |id: &str, title: &str, kind: &str, updated: &str, excerpt: &str| {
        items.push(Summary {
            id: id.to_owned(),
            content_type: "page".to_owned(),
            title: title.to_owned(),
            format: None,
            language: None,
            kinds: vec!["wiki".to_owned(), kind.to_owned()],
            tags: Vec::new(),
            aliases: Vec::new(),
            attributes: Vec::new(),
            rev: 1,
            created: String::new(),
            updated_label: updated.to_owned(),
            excerpt: excerpt.to_owned(),
            outgoing_count: None,
            backlinks_count: None,
            thumbnail: None,
            refs: 0,
        });
    };
    page(
        "p-home",
        "家計の記録",
        "ledger",
        "14:31",
        "毎月の支出を hledger のジャーナルで管理している。",
    );
    page(
        "p-goals",
        "2026年の目標",
        "ledger",
        "昨日",
        "家計の記録を毎週見直す。",
    );
    page(
        "p-receipts",
        "レシート処理",
        "ledger",
        "11/20",
        "レシートは週末にまとめて処理する。",
    );
    page(
        "p-fixed",
        "固定費の見直し",
        "ledger",
        "11/19",
        "毎月の固定費を一覧にする。",
    );
    page(
        "p-review",
        "月次レビュー",
        "ledger",
        "11/20",
        "1か月の支出を振り返り、翌月の予算を決める。",
    );
    page(
        "p-reading",
        "読書ノート",
        "note",
        "昨日",
        "読んだ本の要点を残す。",
    );
    page(
        "p-rust",
        "Rustのメモ",
        "code",
        "11/20",
        "所有権と借用のメモ。",
    );
    page(
        "p-credit",
        "クレジットカード",
        "ledger",
        "11/19",
        "引き落とし日と未払いを確認する。",
    );
    page(
        "p-emoney",
        "電子マネー",
        "ledger",
        "11/17",
        "チャージと残高の記録。",
    );
    page(
        "p-returns",
        "返品・交換",
        "ledger",
        "11/10",
        "レシートの保管と期限。",
    );
    page(
        "p-electricity",
        "電気代",
        "ledger",
        "11/16",
        "前月との差が大きい月を振り返る。",
    );
    page(
        "p-gas",
        "ガス代",
        "ledger",
        "11/16",
        "使用量の変化を確認する。",
    );
    page("p-rent", "家賃", "ledger", "10/28", "更新時期と契約条件。");
    page(
        "p-phone",
        "通信費",
        "ledger",
        "11/05",
        "プラン見直しの候補。",
    );
    page(
        "p-sub",
        "サブスク",
        "ledger",
        "11/14",
        "利用状況と解約候補。",
    );
    page(
        "p-savings",
        "貯金の目標",
        "ledger",
        "10/30",
        "先取りで残す額を決める。",
    );
    page(
        "p-household",
        "家計簿の付け方",
        "ledger",
        "11/18",
        "固定費を先に一覧にする。変動費は前月と比べる。",
    );
    page(
        "p-diary",
        "日記 11/22",
        "diary",
        "11/22",
        "今日の出来事を短く残す。",
    );

    let mut snippet = |id: &str,
                       title: &str,
                       format: &str,
                       language: &str,
                       kinds: &[&str],
                       updated: &str,
                       excerpt: &str| {
        items.push(Summary {
            id: id.to_owned(),
            content_type: "snippet".to_owned(),
            title: title.to_owned(),
            format: Some(format.to_owned()),
            language: Some(language.to_owned()),
            kinds: std::iter::once("wiki".to_owned())
                .chain(kinds.iter().map(|kind| (*kind).to_owned()))
                .collect(),
            tags: Vec::new(),
            aliases: Vec::new(),
            attributes: Vec::new(),
            rev: 1,
            created: String::new(),
            updated_label: updated.to_owned(),
            excerpt: excerpt.to_owned(),
            outgoing_count: None,
            backlinks_count: None,
            thumbnail: None,
            refs: 0,
        });
    };
    snippet(
        JOURNAL_ID,
        "買い物ジャーナル",
        "hledger",
        "ledger",
        &["ledger", "free"],
        "14:31",
        "2026-11-16 * 買い物",
    );
    snippet(
        BUDGET_ID,
        "予算クエリ",
        "hledger",
        "ledger",
        &["ledger"],
        "11/18",
        "2026-11-01 * 予算",
    );
    snippet(
        MONTHLY_ID,
        "月次サマリ",
        "hledger",
        "ledger",
        &["ledger"],
        "10/31",
        "2026-10-31 * 集計",
    );
    // The fixture's link graph, matching the explicit `Links` of the home,
    // reading and rust workspaces plus the home's 2-hop rows (via -> target).
    // Both counts are present so the home's link sort and orphan filter work
    // without a server `list`.
    for item in &mut items {
        let (outgoing, backlinks) = match item.id.as_str() {
            "p-home" => (3, 3),
            "p-goals" => (6, 2),
            "p-receipts" => (4, 1),
            "p-fixed" => (6, 1),
            "p-reading" => (2, 1),
            "p-rust" => (1, 1),
            "p-household" | "p-review" | "p-savings" | "p-credit" | "p-emoney" | "p-returns"
            | "p-electricity" | "p-gas" | "p-rent" | "p-phone" | "p-sub" => (0, 1),
            _ => (0, 0),
        };
        item.outgoing_count = Some(outgoing);
        item.backlinks_count = Some(backlinks);
    }
    items
}

pub(super) fn fixture_summary(id: &str) -> Option<Summary> {
    fixture_summaries()
        .into_iter()
        .find(|summary| summary.id == id)
}

pub(super) fn fixture_workspace(id: &str, title: &str) -> Option<Workspace> {
    match title {
        "家計の記録" => Some(fixture_home()),
        "読書ノート" => Some(fixture_reading()),
        "Rustのメモ" => Some(fixture_rust()),
        _ => fixture_summary(id)
            .or_else(|| {
                fixture_summaries()
                    .into_iter()
                    .find(|summary| summary.title == title)
            })
            .map(|summary| generic_workspace(&summary)),
    }
}

pub(super) fn fixture_page(
    id: &str,
    title: &str,
    kind: &str,
    tags: &[&str],
    body: &str,
) -> Content {
    Content {
        id: id.to_owned(),
        content_type: "page".to_owned(),
        title: title.to_owned(),
        body: body.to_owned(),
        format: None,
        language: None,
        kinds: vec!["wiki".to_owned(), kind.to_owned()],
        tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
        aliases: Vec::new(),
        attributes: Vec::new(),
        rev: 1,
        created: "2026-10-02".to_owned(),
        updated_at: 202611221431,
        updated_label: "14:31".to_owned(),
    }
}

pub(super) fn fixture_snippet(id: &str, title: &str, body: &str) -> Content {
    Content {
        id: id.to_owned(),
        content_type: "snippet".to_owned(),
        title: title.to_owned(),
        body: body.to_owned(),
        format: Some("hledger".to_owned()),
        language: Some("ledger".to_owned()),
        kinds: vec!["wiki".to_owned(), "ledger".to_owned(), "free".to_owned()],
        tags: Vec::new(),
        aliases: Vec::new(),
        attributes: Vec::new(),
        rev: 1,
        created: "2026-10-02".to_owned(),
        updated_at: 202611221431,
        updated_label: "14:31".to_owned(),
    }
}

pub(super) fn fixture_home() -> Workspace {
    let page = fixture_page(
        "p-home",
        "家計の記録",
        "ledger",
        &["家計", "ledger", "毎月"],
        "# 家計の記録\n\n毎月の支出を hledger のジャーナルで管理している。\n\n## 買い物ジャーナル\n\n!```hledger|ledger,free||JOURNAL_ID\n```\n\n## 今月の残高\n\n固定費の見直しは月1回、日曜日にまとめて行う。\n",
    );
    let snippet = fixture_snippet(
        JOURNAL_ID,
        "買い物ジャーナル",
        "2026-11-16 * 買い物\n    支出:食費   1,200 JPY\n    資産:現金  -1,200 JPY\n\n2026-11-17 * 電車\n    支出:交通     420 JPY\n    資産:現金    -420 JPY\n\n; 11月分\n",
    );
    let goals = fixture_summary("p-goals").unwrap();
    let receipts = fixture_summary("p-receipts").unwrap();
    let fixed = fixture_summary("p-fixed").unwrap();
    let target = |id: &str, title: &str, kind: &str, updated: &str, excerpt: &str, refs: usize| {
        let mut summary = fixture_summary(id).unwrap();
        summary.title = title.to_owned();
        summary.kinds = vec!["wiki".to_owned(), kind.to_owned()];
        summary.updated_label = updated.to_owned();
        summary.excerpt = excerpt.to_owned();
        summary.refs = refs;
        summary
    };
    let mut two_hop = Vec::new();
    let mut hop = |via: &Summary, target: Summary, reason: &str| {
        two_hop.push(TwoHop {
            via: via.clone(),
            target,
            reason: reason.to_owned(),
        });
    };
    hop(
        &goals,
        target(
            "p-household",
            "家計簿の付け方",
            "ledger",
            "11/18",
            "固定費を先に一覧にする。変動費は前月と比べる。",
            3,
        ),
        "共通タグ: 家計",
    );
    hop(
        &goals,
        target(
            "p-review",
            "毎月のレビュー",
            "ledger",
            "11/20",
            "1か月の支出を振り返り、翌月の予算を決める。",
            2,
        ),
        "共通タグ: 家計",
    );
    hop(
        &receipts,
        target(
            "p-credit",
            "クレジットカード",
            "ledger",
            "11/19",
            "引き落とし日と未払いを確認する。",
            3,
        ),
        "3 リンク",
    );
    hop(
        &fixed,
        target(
            "p-electricity",
            "電気代",
            "ledger",
            "11/16",
            "前月との差が大きい月を振り返る。",
            4,
        ),
        "共通タグ: 固定費",
    );
    let two_hop_all = {
        // The shelf shows all of them; the inspector and fixture summary above only use the
        // first three. Keep the design's twelve rows available for the open shelf.
        let extra = [
            (
                &goals,
                target(
                    "p-fixed-inner",
                    "固定費の内訳",
                    "ledger",
                    "11/12",
                    "家賃・電気・通信の内訳をまとめる。",
                    1,
                ),
            ),
            (
                &goals,
                target(
                    "p-savings",
                    "貯金の目標",
                    "ledger",
                    "10/30",
                    "先取りで残す額を決める。",
                    0,
                ),
            ),
            (
                &receipts,
                target(
                    "p-emoney",
                    "電子マネー",
                    "ledger",
                    "11/17",
                    "チャージと残高の記録。",
                    2,
                ),
            ),
            (
                &receipts,
                target(
                    "p-returns",
                    "返品・交換",
                    "ledger",
                    "11/10",
                    "レシートの保管と期限。",
                    1,
                ),
            ),
            (
                &fixed,
                target(
                    "p-gas",
                    "ガス代",
                    "ledger",
                    "11/16",
                    "使用量の変化を確認する。",
                    2,
                ),
            ),
            (
                &fixed,
                target(
                    "p-rent",
                    "家賃",
                    "ledger",
                    "10/28",
                    "更新時期と契約条件。",
                    1,
                ),
            ),
            (
                &fixed,
                target(
                    "p-phone",
                    "通信費",
                    "ledger",
                    "11/05",
                    "プラン見直しの候補。",
                    2,
                ),
            ),
            (
                &fixed,
                target(
                    "p-sub",
                    "サブスク",
                    "ledger",
                    "11/14",
                    "利用状況と解約候補。",
                    3,
                ),
            ),
        ];
        for (via, target) in extra {
            two_hop.push(TwoHop {
                via: via.clone(),
                target,
                reason: "2-hop".to_owned(),
            });
        }
        two_hop
    };
    let related = vec![
        fixture_summary(BUDGET_ID).unwrap(),
        fixture_summary(MONTHLY_ID).unwrap(),
    ];
    Workspace {
        page,
        before: vec!["毎月の支出を hledger のジャーナルで管理している。".to_owned()],
        after: vec!["固定費の見直しは月1回、日曜日にまとめて行う。".to_owned()],
        snippet: Some(snippet),
        embeds: Vec::new(),
        outline: vec![
            OutlineItem {
                level: 1,
                title: "家計の記録".to_owned(),
                line: 1,
            },
            OutlineItem {
                level: 2,
                title: "買い物ジャーナル".to_owned(),
                line: 5,
            },
            OutlineItem {
                level: 2,
                title: "今月の残高".to_owned(),
                line: 10,
            },
            OutlineItem {
                level: 2,
                title: "固定費の見直し".to_owned(),
                line: 14,
            },
        ],
        links: Links {
            outgoing: vec![goals.clone(), receipts.clone(), fixed.clone()],
            backlinks: vec![goals, receipts, fixed],
            two_hop: two_hop_all,
        },
        related,
        recent: fixture_recent(),
        info: PageInfo {
            created: "2026-10-02 09:00".to_owned(),
            updated: "2026-12-21 14:31".to_owned(),
            created_at: 0,
            updated_at: 0,
            word_count: 642,
            tags: "家計, ledger, 毎月".to_owned(),
            attributes: Vec::new(),
        },
    }
}

pub(super) fn fixture_reading() -> Workspace {
    let page = fixture_page(
        READING_ID,
        "読書ノート",
        "note",
        &["note", "読書"],
        "# 読書ノート\n\n読んだ本の要点を残す。\n\n## 最近の本\n\n- [[p-goals|2026年の目標]]\n- [[p-rust|Rustのメモ]]\n",
    );
    publish_reading(page)
}

pub(super) fn publish_reading(mut page: Content) -> Workspace {
    page.updated_label = "昨日".to_owned();
    let goals = fixture_summary("p-goals").unwrap();
    let rust = fixture_summary(RUST_ID).unwrap();
    Workspace {
        page: page.clone(),
        before: vec!["読んだ本の要点を残す。".to_owned()],
        after: Vec::new(),
        snippet: None,
        embeds: Vec::new(),
        outline: vec![
            OutlineItem {
                level: 1,
                title: "読書ノート".to_owned(),
                line: 1,
            },
            OutlineItem {
                level: 2,
                title: "最近の本".to_owned(),
                line: 5,
            },
        ],
        links: Links {
            outgoing: vec![goals.clone(), rust],
            backlinks: vec![goals],
            two_hop: Vec::new(),
        },
        related: Vec::new(),
        recent: fixture_recent(),
        info: PageInfo {
            created: "2026-10-12 08:45".to_owned(),
            updated: "2026-12-23 10:20".to_owned(),
            created_at: 0,
            updated_at: 0,
            word_count: 128,
            tags: "note, 読書".to_owned(),
            attributes: Vec::new(),
        },
    }
}

pub(super) fn fixture_rust() -> Workspace {
    let mut page = fixture_page(
        RUST_ID,
        "Rustのメモ",
        "code",
        &["code", "Rust"],
        "# Rustのメモ\n\n所有権と借用のメモ。\n\n```rust\nfn main() {\n    let s = String::from(\"hello\");\n    println!(\"{s}\");\n}\n```\n\n- [[p-reading|読書ノート]]\n",
    );
    page.updated_label = "11/20".to_owned();
    let reading = fixture_summary(READING_ID).unwrap();
    Workspace {
        page: page.clone(),
        before: vec!["所有権と借用のメモ。".to_owned()],
        after: Vec::new(),
        snippet: None,
        embeds: Vec::new(),
        outline: vec![OutlineItem {
            level: 1,
            title: "Rustのメモ".to_owned(),
            line: 1,
        }],
        links: Links {
            outgoing: vec![reading.clone()],
            backlinks: vec![reading],
            two_hop: Vec::new(),
        },
        related: Vec::new(),
        recent: fixture_recent(),
        info: PageInfo {
            created: "2026-10-15 11:05".to_owned(),
            updated: "2026-11-20 11:20".to_owned(),
            created_at: 0,
            updated_at: 0,
            word_count: 96,
            tags: "code, Rust".to_owned(),
            attributes: Vec::new(),
        },
    }
}

pub(super) fn generic_workspace(summary: &Summary) -> Workspace {
    let page = Content {
        id: summary.id.clone(),
        content_type: summary.content_type.clone(),
        title: summary.title.clone(),
        body: format!("# {}\n\n{}\n", summary.title, summary.excerpt),
        format: summary.format.clone(),
        language: summary.language.clone(),
        kinds: summary.kinds.clone(),
        tags: Vec::new(),
        aliases: Vec::new(),
        attributes: summary.attributes.clone(),
        rev: summary.rev,
        created: "2026-10-20".to_owned(),
        updated_at: 0,
        updated_label: summary.updated_label.clone(),
    };
    Workspace {
        page,
        before: vec![summary.excerpt.clone()],
        after: Vec::new(),
        snippet: None,
        embeds: Vec::new(),
        outline: vec![OutlineItem {
            level: 1,
            title: summary.title.clone(),
            line: 1,
        }],
        links: Links::default(),
        related: Vec::new(),
        recent: fixture_recent(),
        info: PageInfo {
            created: "2026-10-20 09:00".to_owned(),
            updated: summary.updated_label.clone(),
            created_at: 0,
            updated_at: 0,
            word_count: summary.excerpt.split_whitespace().count(),
            tags: summary.kind_label(),
            attributes: Vec::new(),
        },
    }
}

pub(super) fn fixture_recent() -> Vec<Summary> {
    let ids = ["p-home", "p-reading", "p-rust", "p-diary"];
    ids.iter().filter_map(|id| fixture_summary(id)).collect()
}
