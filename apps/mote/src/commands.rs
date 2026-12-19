use super::*;

pub(super) async fn capture(
    args: QArgs,
    node: Option<String>,
    token_file: Option<PathBuf>,
    owner: bool,
    output: Output,
) -> Result<()> {
    let raw = match args.text {
        Some(text) if text != "-" => text,
        Some(_) => read_stdin_capture()?,
        None if io::stdin().is_terminal() => {
            return Err(Error::Message(
                "no text; pass TEXT, use `-` to read stdin, or pipe input".into(),
            ));
        }
        None => read_stdin_capture()?,
    };
    let body = prepare_body(raw)?;
    let pending = PendingCapture::new(body, args.reply_to)?;
    let spool = Spool::open()?;
    let path = spool.save(&pending)?;
    let client = match open_client(node, token_file, owner).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!(
                "mote: request kept at {}; retry with `mote retry {}`",
                path.display(),
                pending.short_id()
            );
            return Err(error);
        }
    };
    match send_pending(&client, &pending).await {
        Ok((id, update_id)) => {
            if let Err(error) = spool.remove(&pending) {
                eprintln!(
                    "mote: saved {id}, but could not remove pending record {}: {error}",
                    path.display()
                );
            }
            print_saved(&id, &update_id, output)
        }
        Err(error) => {
            eprintln!(
                "mote: request kept at {}; retry with `mote retry {}`",
                path.display(),
                pending.short_id()
            );
            Err(error)
        }
    }
}

pub(super) fn print_saved(id: &str, update_id: &str, output: Output) -> Result<()> {
    if output.json {
        writeln!(
            io::stdout(),
            "{}",
            serde_json::to_string_pretty(&json!({
                "id": id,
                "saved": true,
                "update_id": update_id,
            }))?
        )?;
    } else {
        writeln!(io::stdout(), "{id}")?;
    }
    Ok(())
}

pub(super) async fn send_pending(
    client: &Client,
    pending: &PendingCapture,
) -> Result<(String, String)> {
    let reply_to = match pending.reply_to.as_deref() {
        Some(id) => Some(resolve(client, id).await?.id),
        None => None,
    };
    let content_id = ContentId(unhex::<32>(&pending.content_id).map_err(|_| {
        Error::Message(format!(
            "pending record has an invalid content ID: {}",
            pending.content_id
        ))
    })?);
    let request_id = RequestId(unhex::<32>(&pending.request_id).map_err(|_| {
        Error::Message(format!(
            "pending record has an invalid request ID: {}",
            pending.request_id
        ))
    })?);
    let request = SaveRequest {
        request_id,
        content_id,
        command: SaveCommand::Create {
            fields: mote_core::create_fields(
                &pending.body,
                pending.created_at_micros,
                reply_to.as_deref(),
            )?,
        },
    };
    let result = client.save(&request).await?;
    verify_save_result(&result)?;
    let update_id = result
        .get("update_id")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Message("malformed save response: missing update_id".into()))?
        .to_owned();
    Ok((pending.content_id.clone(), update_id))
}

pub(super) fn pending_cmd(output: Output, clock: &Clock) -> Result<()> {
    let pending = Spool::open()?.list()?;
    if output.json {
        let records: Vec<_> = pending
            .iter()
            .map(|record| {
                json!({
                    "id": record.content_id,
                    "created_at_micros": record.created_at_micros,
                    "reply_to": record.reply_to,
                    "body": record.body,
                })
            })
            .collect();
        writeln!(io::stdout(), "{}", serde_json::to_string_pretty(&records)?)?;
        return Ok(());
    }
    if pending.is_empty() {
        if !output.json {
            writeln!(io::stdout(), "no pending captures")?;
        }
        return Ok(());
    }
    for record in pending {
        let reply = record
            .reply_to
            .as_deref()
            .map(|id| format!(" -> {}", one_line(id)))
            .unwrap_or_default();
        writeln!(
            io::stdout(),
            "{}  {}  {}{}",
            clock.format(Some(record.created_at_micros)),
            record.short_id(),
            record.preview(72),
            reply
        )?;
    }
    Ok(())
}

pub(super) fn forget_cmd(id: &str, output: Output) -> Result<()> {
    let spool = Spool::open()?;
    let _lock = spool.lock()?;
    let pending = spool.find(id)?;
    spool.remove(&pending)?;
    if output.json {
        writeln!(
            io::stdout(),
            "{}",
            serde_json::to_string_pretty(&json!({
                "id": pending.content_id,
                "forgotten": true,
            }))?
        )?;
    } else {
        writeln!(io::stdout(), "forgot {}", pending.short_id())?;
    }
    Ok(())
}

pub(super) async fn retry(client: &Client, id: Option<String>, output: Output) -> Result<()> {
    let spool = Spool::open()?;
    let _lock = spool.lock()?;
    let pending = match id {
        Some(prefix) => vec![spool.find(&prefix)?],
        None => spool.list()?,
    };
    if pending.is_empty() {
        return Err(Error::Message("no pending captures".into()));
    }
    let mut results = Vec::new();
    let mut failures = 0;
    for record in pending {
        match send_pending(client, &record).await {
            Ok((id, update_id)) => {
                if let Err(error) = spool.remove(&record) {
                    eprintln!("mote: saved {id}, but could not remove pending record: {error}");
                }
                if !output.json {
                    writeln!(io::stdout(), "retried {id}")?;
                }
                results.push(json!({
                    "id": id,
                    "saved": true,
                    "update_id": update_id,
                }));
            }
            Err(error) => {
                failures += 1;
                eprintln!("mote: {}: {}", record.short_id(), render_error(&error));
                results.push(json!({
                    "id": record.content_id,
                    "error": render_error(&error),
                }));
            }
        }
    }
    if output.json {
        writeln!(io::stdout(), "{}", serde_json::to_string_pretty(&results)?)?;
    }
    if failures > 0 {
        return Err(Error::Message(format!(
            "{failures} pending capture(s) still require retry"
        )));
    }
    Ok(())
}

pub(super) async fn list(
    client: &Client,
    args: ListArgs,
    output: Output,
    clock: &Clock,
) -> Result<()> {
    let filter = Filter {
        archive: args.archive_filter(),
        pinned_only: args.pinned,
    };
    let condition = mote_core::query_condition(&filter);
    let search_ids = match args.search.as_deref().map(str::trim) {
        Some(query) if !query.is_empty() => {
            Some(search_all_ids(client, query, condition.clone()).await?)
        }
        _ => None,
    };
    let (mut captures, total) = select(
        fetch_all(client, condition).await?,
        filter,
        search_ids.as_deref(),
        args.order(),
        args.reverse,
        args.limit,
    );
    if args.limit > 0 && total > captures.len() {
        eprintln!(
            "mote: showing {} of {}; use --limit 0 for all",
            captures.len(),
            total
        );
    }
    print_captures(&mut captures, output, clock)
}

pub(super) async fn search(
    client: &Client,
    args: SearchArgs,
    output: Output,
    clock: &Clock,
) -> Result<()> {
    let query = args.query.trim();
    if query.is_empty() {
        return Err(Error::Message("search query is empty".into()));
    }
    let filter = Filter {
        archive: args.archive_filter(),
        pinned_only: args.pinned,
    };
    let condition = mote_core::query_condition(&filter);
    let mut ids = search_all_ids(client, query, condition).await?;
    if args.reverse {
        ids.reverse();
    }
    let total = ids.len();
    if args.limit > 0 {
        ids.truncate(args.limit);
    }
    if args.limit > 0 && total > ids.len() {
        eprintln!(
            "mote: showing {} of {}; use --limit 0 for all",
            ids.len(),
            total
        );
    }
    let mut captures = Vec::with_capacity(ids.len());
    for id in ids {
        let content_id = content_id(&id)?;
        let view = client.get_read_only(content_id).await?;
        let capture = Capture::from_view(&view)
            .map_err(|error| Error::Message(format!("content {id}: {error}")))?;
        captures.push(capture);
    }
    print_captures(&mut captures, output, clock)
}

/// Fetches every Search result ID in node ranking order. Cursors expire after
/// five minutes; a long scan restarts once from a fresh fixed search.
pub(super) async fn search_all_ids(
    client: &Client,
    query: &str,
    condition: protocol::query::Condition,
) -> Result<Vec<String>> {
    const PAGE: u32 = 32;
    const MAX_RESULTS: usize = 100_000;
    let fields = [SearchField::Body];
    let mut restarted = false;
    'search: loop {
        let mut page = client
            .search(query, Some(&fields), condition.clone(), PAGE)
            .await?;
        let mut ids = Vec::new();
        loop {
            for item in &page.items {
                ids.push(protocol::hex(&item.id.0));
                if ids.len() > MAX_RESULTS {
                    return Err(Error::Message(format!(
                        "more than {MAX_RESULTS} search results; narrow the query"
                    )));
                }
            }
            match page.next {
                Some(cursor) => match client.search_next(cursor, PAGE).await {
                    Ok(next) => page = next,
                    Err(harmion_client::Error::Api(api)) if api.status == 410 && !restarted => {
                        restarted = true;
                        continue 'search;
                    }
                    Err(error) => return Err(error.into()),
                },
                None => return Ok(ids),
            }
        }
    }
}

pub(super) fn select(
    captures: Vec<Capture>,
    filter: Filter,
    search_ids: Option<&[String]>,
    order: Sort,
    reverse: bool,
    limit: usize,
) -> (Vec<Capture>, usize) {
    let ids = search_ids.map(|ids| {
        ids.iter()
            .cloned()
            .collect::<std::collections::HashSet<_>>()
    });
    let mut captures: Vec<_> = captures
        .into_iter()
        .filter(|capture| filter.matches(capture))
        .filter(|capture| ids.as_ref().is_none_or(|ids| ids.contains(&capture.id)))
        .collect();
    let total = captures.len();
    mote_core::sort_captures(&mut captures, order);
    if reverse {
        captures.reverse();
    }
    if limit > 0 {
        captures.truncate(limit);
    }
    (captures, total)
}

pub(super) async fn show(
    client: &Client,
    args: ShowArgs,
    output: Output,
    clock: &Clock,
) -> Result<()> {
    if args.meta && (output.json || output.tsv) {
        return Err(Error::Message(
            "--meta cannot be combined with --json or --tsv".into(),
        ));
    }
    let capture = resolve(client, &args.id).await?;
    if output.json {
        writeln!(io::stdout(), "{}", serde_json::to_string_pretty(&capture)?)?;
        return Ok(());
    }
    if output.tsv {
        print_tsv(&capture)?;
        return Ok(());
    }
    if args.meta {
        print_meta(&capture, clock)?;
    }
    let stdout = io::stdout();
    if stdout.is_terminal() {
        let text = terminal_text(&capture.body);
        stdout.lock().write_all(text.as_bytes())?;
        if !text.ends_with('\n') {
            writeln!(io::stdout())?;
        }
    } else {
        stdout.lock().write_all(capture.body.as_bytes())?;
    }
    Ok(())
}

pub(super) async fn mutate(
    client: &Client,
    ids: Vec<String>,
    mutation: Mutation,
    output: Output,
) -> Result<()> {
    if ids.is_empty() {
        return Err(Error::Message("no capture IDs given".into()));
    }
    let mut results = Vec::new();
    let mut failures = 0;
    for id in ids {
        match apply_mutation(client, &id, mutation).await {
            Ok(result) => {
                if !output.json {
                    writeln!(
                        io::stdout(),
                        "{} {}{}",
                        mutation.label(),
                        result["short_id"].as_str().unwrap_or(&id),
                        if result["changed"].as_bool().unwrap_or(false) {
                            ""
                        } else {
                            " (unchanged)"
                        }
                    )?;
                }
                results.push(result);
            }
            Err(error) => {
                failures += 1;
                eprintln!("mote: {id}: {}", render_error(&error));
                results.push(json!({
                    "id": id,
                    "action": mutation.label(),
                    "error": render_error(&error),
                }));
            }
        }
    }
    if output.json {
        writeln!(io::stdout(), "{}", serde_json::to_string_pretty(&results)?)?;
    }
    if failures > 0 {
        return Err(Error::Message(format!(
            "{failures} operation(s) failed; the other changes remain committed"
        )));
    }
    Ok(())
}

pub(super) async fn apply_mutation(client: &Client, id: &str, mutation: Mutation) -> Result<Value> {
    let capture = resolve(client, id).await?;
    if capture.session_open && matches!(mutation, Mutation::Archive) {
        return Err(Error::Message(
            "capture session is open; complete it on the creating device before archiving".into(),
        ));
    }
    if capture.conflicted || capture.deletion_conflict {
        return Err(Error::Message("capture has unresolved conflicts".into()));
    }
    let changed = mutation.changes(&capture);
    if changed {
        let token = capture
            .token()
            .ok_or_else(|| Error::Message("read view has no edit token".into()))?;
        let fields = match mutation {
            Mutation::Archive => mote_core::archive_fields(true, Some(now_micros()?))?,
            Mutation::Unarchive => mote_core::archive_fields(false, None)?,
            Mutation::Pin => mote_core::pin_fields(true),
            Mutation::Unpin => mote_core::pin_fields(false),
        };
        let request =
            SaveRequest {
                request_id: RequestId(random_id()?),
                content_id: content_id(&capture.id)?,
                command: SaveCommand::Edit {
                    token: EditToken(unhex_bytes(token, MAX_EDIT_TOKEN_BYTES).map_err(|_| {
                        Error::Message("read view has an invalid edit token".into())
                    })?),
                    fields,
                },
            };
        let result = client.save(&request).await?;
        verify_save_result(&result)?;
        if !result.get("view").is_some_and(Value::is_object) {
            return Err(Error::Message(
                "change was accepted but the node returned no read view; verify with `mote show`"
                    .into(),
            ));
        }
        if let Some(short_id) = save_conflicts(&result)? {
            return Err(Error::Message(format!(
                "{short_id} was accepted with conflicts; verify before trusting the change"
            )));
        }
    }
    Ok(json!({
        "id": capture.id,
        "short_id": capture.short_id(),
        "action": mutation.label(),
        "changed": changed,
    }))
}

pub(super) fn verify_save_result(result: &Value) -> Result<()> {
    let saved = result
        .get("saved")
        .and_then(Value::as_bool)
        .ok_or_else(|| Error::Message("malformed save response: missing saved".into()))?;
    if !saved {
        return Err(Error::Message("node did not confirm the change".into()));
    }
    result
        .get("update_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| Error::Message("malformed save response: missing update_id".into()))?;
    Ok(())
}

pub(super) fn save_conflicts(result: &Value) -> Result<Option<String>> {
    let Some(view) = result.get("view") else {
        return Ok(None);
    };
    if view.is_null() {
        return Ok(None);
    }
    let capture = Capture::from_view(view)?;
    Ok((capture.conflicted || capture.deletion_conflict).then(|| capture.short_id().to_owned()))
}

#[derive(Clone, Copy)]
pub(super) enum Mutation {
    Archive,
    Unarchive,
    Pin,
    Unpin,
}

impl Mutation {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Archive => "archived",
            Self::Unarchive => "unarchived",
            Self::Pin => "pinned",
            Self::Unpin => "unpinned",
        }
    }

    pub(super) fn changes(self, capture: &Capture) -> bool {
        match self {
            Self::Archive => !capture.archived,
            Self::Unarchive => capture.archived,
            Self::Pin => !capture.pinned,
            Self::Unpin => capture.pinned,
        }
    }
}

pub(super) async fn fetch_all(
    client: &Client,
    condition: protocol::query::Condition,
) -> Result<Vec<Capture>> {
    const PAGE: u32 = 32;
    const MAX_CAPTURES: usize = 100_000;
    let mut restarted = false;
    'pages: loop {
        let mut page = client.query(condition.clone(), PAGE).await?;
        let mut captures = Vec::new();
        let mut skipped = 0usize;
        loop {
            for item in &page.items {
                match Capture::from_view(item) {
                    Ok(capture) => captures.push(capture),
                    Err(_) => skipped += 1,
                }
                if captures.len() > MAX_CAPTURES {
                    return Err(Error::Message(format!(
                        "more than {MAX_CAPTURES} captures; narrow the query"
                    )));
                }
            }
            match page.next {
                Some(cursor) => match client.query_next(cursor, PAGE).await {
                    Ok(next) => page = next,
                    // Query cursors live for five minutes. If a long scan
                    // outlives one, restart from a fresh fixed snapshot once.
                    Err(harmion_client::Error::Api(api)) if api.status == 410 && !restarted => {
                        restarted = true;
                        continue 'pages;
                    }
                    Err(error) => return Err(error.into()),
                },
                None => {
                    if skipped > 0 {
                        eprintln!("mote: skipped {skipped} malformed capture view(s)");
                    }
                    return Ok(captures);
                }
            }
        }
    }
}

pub(super) async fn resolve(client: &Client, value: &str) -> Result<Capture> {
    let id = normalize_id(value)?;
    if id.len() == 64 {
        let view = client
            .get(ContentId(unhex::<32>(&id).map_err(|_| {
                Error::Message(format!("invalid content ID `{value}`"))
            })?))
            .await?;
        let capture = Capture::from_view(&view)
            .map_err(|error| Error::Message(format!("content {id}: {error}")))?;
        if capture.id != id {
            return Err(Error::Message(format!(
                "node returned a different content ID for `{value}`"
            )));
        }
        return Ok(capture);
    }
    let captures = fetch_all(
        client,
        protocol::query::Condition::Kind(mote_core::CAPTURE_KIND.into()),
    )
    .await?;
    let mut matches: Vec<Capture> = captures
        .into_iter()
        .filter(|capture| capture.id.starts_with(&id))
        .collect();
    match matches.len() {
        0 => Err(Error::Message(format!("no capture matches `{value}`"))),
        1 => {
            let selected = matches.remove(0);
            // A query item is a fixed, possibly older snapshot. Mutations need
            // the current edit token and attributes, so refresh before returning.
            let view = client.get(content_id(&selected.id)?).await?;
            let capture = Capture::from_view(&view)
                .map_err(|error| Error::Message(format!("content {}: {error}", selected.id)))?;
            if capture.id != selected.id {
                return Err(Error::Message(format!(
                    "node returned a different content ID for `{value}`"
                )));
            }
            Ok(capture)
        }
        _ => Err(Error::Message(format!(
            "`{value}` is ambiguous: {}",
            matches
                .iter()
                .map(|capture| capture.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

pub(super) fn normalize_id(value: &str) -> Result<String> {
    let id = value.trim().to_ascii_lowercase();
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::Message(format!("invalid content ID `{value}`")));
    }
    Ok(id)
}

pub(super) fn content_id(value: &str) -> Result<ContentId> {
    Ok(ContentId(unhex::<32>(value).map_err(|_| {
        Error::Message("invalid content ID".into())
    })?))
}
