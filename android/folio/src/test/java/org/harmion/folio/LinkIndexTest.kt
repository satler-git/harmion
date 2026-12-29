package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.json.JSONObject

class LinkIndexTest {

    private fun page(
        id: String,
        title: String,
        body: String,
        updated: Long = 0,
        aliases: List<String> = emptyList(),
        contentType: String = "page",
        createdAt: Long = 0,
        kinds: Set<String> = setOf("wiki"),
    ) = Page(
        id = id,
        title = title,
        body = body,
        kinds = kinds,
        updatedAt = updated,
        aliases = aliases,
        contentType = contentType,
        createdAt = createdAt,
    )

    private val a = page("a", "A", "see [[id:b|B]] and [[id:c]] and ![[id:e]]")
    private val b = page("b", "B", "back to [[id:a]]")
    private val c = page("c", "C", "points at [[id:d]]")
    private val d = page("d", "D", "leaf")
    private val e = page("e", "E", "embedded only")

    @Test
    fun `parses inline and embed links`() {
        assertEquals(listOf("id:b|B", "id:c", "id:e"), parseLinks(a.body).map { it.target })
    }

    @Test
    fun `links inside fenced code are not links`() {
        val body = "text\n```\n[[id:ghost]]\n```\n[[id:b]]"
        assertEquals(listOf("id:b"), parseLinks(body).map { it.target })
    }

    @Test
    fun `links inside inline code are not links`() {
        assertEquals(listOf("id:b"), parseLinks("use `[[id:ghost]]` then [[id:b]]").map { it.target })
    }

    @Test
    fun `a single bracket inside the label still parses`() {
        val body = "[[id:b|Title ] x]]"
        assertEquals(listOf("id:b|Title ] x"), parseLinks(body).map { it.target })
    }

    @Test
    fun `resolves ids and unambiguous titles`() {
        val index = LinkIndex(listOf(a, b, c, d, e))
        assertEquals("b", index.resolve("id:b"))
        assertEquals("b", index.resolve("B"))
        assertNull(index.resolve("missing"))
        assertNull(index.resolve("id:zzzz"))
    }

    @Test
    fun `canonical id links with a label or fragment resolve`() {
        val index = LinkIndex(listOf(a, b, c, d, e))
        assertEquals("b", index.resolve("id:b|B"))
        assertEquals("b", index.resolve("id:b#section"))
        // `a` links to `b` only through the canonical, labelled form.
        assertEquals(listOf("a"), index.backlinks("b").map { it.id })
    }

    @Test
    fun `a title fragment resolves to the page`() {
        val index = LinkIndex(listOf(a, b, c, d, e))
        assertEquals("b", index.resolve("B#section"))
    }

    @Test
    fun `a title link resolves even when the target comes later in the list`() {
        val source = page("s", "S", "see [[Later]]")
        val target = page("t", "Later", "x", updated = 1)
        val index = LinkIndex(listOf(source, target))
        assertEquals("t", index.resolve("Later"))
        assertEquals(listOf("s"), index.backlinks("t").map { it.id })
    }

    @Test
    fun `duplicate titles stay unresolved instead of picking one`() {
        val index = LinkIndex(listOf(page("1", "Same", ""), page("2", "Same", ""), page("3", "Other", "[[Same]]")))
        assertNull(index.resolve("Same"))
        assertTrue(index.backlinks("1").isEmpty())
        assertTrue(index.backlinks("2").isEmpty())
    }

    @Test
    fun `a title containing a pipe is preferred over the label split`() {
        val index = LinkIndex(listOf(page("x", "A|B", ""), page("y", "A", ""), page("z", "Z", "[[A|B]]")))
        assertEquals("x", index.resolve("A|B"))
    }

    @Test
    fun `aliases and bare content ids resolve with shared ambiguity and backlinks`() {
        val targetId = "a".repeat(64)
        val target = page(targetId, "Target", "", aliases = listOf("別名", "Unique"), createdAt = 10)
        val other = page("other", "Other", "[[Unique]]", aliases = listOf("別名"), createdAt = 20)
        val source = page(
            "source",
            "Source",
            "[[別名]] [[id:$targetId]] [[$targetId]] [[Unique]] [[Shared]]",
            createdAt = 30,
        )
        val third = page("third", "Third", "[[Shared]]", createdAt = 40)
        val index = LinkIndex(listOf(source, target, other, third))

        assertNull(index.resolve("別名"))
        assertEquals(listOf(targetId, "other"), index.candidates("別名").map { it.id })
        assertEquals(targetId, index.resolve("id:$targetId"))
        assertEquals(targetId, index.resolve(targetId))
        assertEquals(targetId, index.resolve("Unique"))
        assertEquals(listOf("other", "source"), index.backlinks(targetId).map { it.id })
        assertTrue(
            index.related("source").any { it.page == "third" && it.via == "missing:Shared" },
        )
    }

    @Test
    fun `snippets attachments and settings do not resolve as normal page titles`() {
        val snippet = page(
            "s",
            "Shared",
            "[[Shared]]",
            aliases = listOf("SnippetAlias"),
            contentType = "snippet",
        )
        val attachment = page("att", "Image", "", contentType = "attachment")
        val settings = page(
            "settings",
            "Settings",
            "",
            kinds = setOf("wiki", "folio-settings"),
        )
        val page = page("p", "Shared", "[[Image]] [[s]] [[id:att]]")
        val index = LinkIndex(listOf(page, snippet, attachment, settings))

        assertEquals("p", index.resolve("Shared"))
        assertEquals(listOf("p"), index.pagesWithTitle("Shared").map { it.id })
        assertNull(index.resolve("Image"))
        assertNull(index.resolve("SnippetAlias"))
        assertNull(index.resolve("Settings"))
        assertTrue(index.candidates("Settings").isEmpty())
        assertEquals("s", index.resolve("s"))
        assertEquals("att", index.resolve("id:att"))
        assertEquals("att", index.resolve("att"))
    }

    @Test
    fun `same title candidates follow createdAt then content id`() {
        val z = page("z", "Same", "", updated = 999, createdAt = 1)
        val y = page("y", "Same", "", updated = 0, createdAt = 2)
        val a = page("a", "Same", "", updated = 500, createdAt = 2)
        val index = LinkIndex(listOf(z, y, a))

        assertEquals(listOf("z", "a", "y"), index.pagesWithTitle("Same").map { it.id })
        assertEquals(3, index.titleCount("Same"))
    }

    @Test
    fun `backlinks follow the body and exclude self links`() {
        val index = LinkIndex(listOf(a, b, c, d, e))
        assertEquals(listOf("b"), index.backlinks("a").map { it.id })
        assertEquals(listOf("c"), index.backlinks("d").map { it.id })
        assertTrue(index.backlinks("e").isEmpty())
        assertTrue(index.linksOf("a").none { it.target.startsWith("id:e") })
        val selfish = page("s", "S", "[[id:s]]")
        assertTrue(LinkIndex(listOf(selfish)).backlinks("s").isEmpty())
    }

    @Test
    fun `two hop finds pages two steps away and reports the route`() {
        val index = LinkIndex(listOf(a, b, c, d, e))
        assertEquals("c", index.related("a").firstOrNull { it.page == "d" }?.via)
    }

    @Test
    fun `direct neighbours are not repeated as related`() {
        val ids = LinkIndex(listOf(a, b, c, d, e)).related("a").map { it.page }
        assertFalse("b" in ids)
        assertFalse("c" in ids)
        assertFalse("e" in ids)
    }

    @Test
    fun `a page never relates to itself`() {
        assertTrue(LinkIndex(listOf(a, b, c, d, e)).related("a").none { it.page == "a" })
    }

    @Test
    fun `related is capped and ordered deterministically`() {
        val leaves = (1..60).map { page("q$it", "Q$it", "") }
        val roots = (1..60).map { page("p$it", "P$it", "[[id:root]] [[id:q$it]]") }
        val index = LinkIndex(leaves + roots + page("root", "Root", ""))
        val first = index.related("root")
        assertEquals(40, first.size)
        assertEquals(first.map { it.page }, index.related("root").map { it.page })
    }

    @Test
    fun `related excerpts show plain labels and omit an empty body`() {
        assertEquals("次の植物 と 紅葉", a.copy(body = "[[次の植物]] と [[id:b|紅葉]]").bodyExcerpt())
        assertNull(a.copy(body = " \n\t").bodyExcerpt())
    }

    @Test
    fun `preview boundary preserves emoji and combining characters`() {
        val prefix = "あ".repeat(159)
        for (character in listOf("🌱", "e\u0301")) {
            assertEquals(prefix + character, a.copy(body = prefix + character + "後").bodyExcerpt())
        }
    }

    @Test
    fun `a malformed view is dropped instead of failing the batch`() {
        val broken = org.json.JSONObject().put("content", org.json.JSONObject().put("id", "x"))
        assertEquals("x", pageFrom(broken)?.id)
    }

    @Test
    fun `incremental reconcile matches a full rebuild and reuses unchanged pages`() {
        val hex = "a".repeat(64)
        val attachmentId = "b".repeat(64)
        val source =
            page(
                "source",
                "Source",
                "[[別名]] [[$hex]] [[Missing]] [[id:$hex]] ![[id:$attachmentId]]",
                updated = 5,
            )
        val target =
            page(
                hex,
                "Target",
                "",
                updated = 2,
                aliases = listOf("別名", "Shared"),
                createdAt = 20,
            )
        val other =
            page("other", "Other", "[[Shared]]", updated = 1, aliases = listOf("Shared"), createdAt = 10)
        val oldDuplicate = page("dup-old", "Same", "", createdAt = 1)
        val attachment =
            page(attachmentId, "Image", "", contentType = "attachment")
        val settings = page("settings", "Settings", "", kinds = setOf("wiki", "folio-settings"))
        val keep = page("keep", "Keep", "[[Source]]", updated = 3)
        val initial = LinkIndex(listOf(source, target, other, oldDuplicate, attachment, settings, keep))

        val renamedSource =
            page(
                "source",
                "Source",
                "[[Renamed]] [[別名]] [[Shared]] [[$hex]] ![[id:$attachmentId]] [[Missing Two]]",
                updated = 6,
            )
        val renamedTarget =
            target.copy(title = "Renamed", aliases = listOf("別名"), updatedAt = 7)
        val snippet = attachment.copy(contentType = "snippet")
        val newDuplicate = page("new-dup", "Renamed", "[[Shared]]", updated = 9, createdAt = 1)
        val newSource = page("new-source", "New Source", "[[id:$hex]] [[Missing Two]]", updated = 8)
        val missA = page("miss-a", "Miss A", "[[Only Missing]]", updated = 4)
        val missB = page("miss-b", "Miss B", "[[Only Missing]]", updated = 3)
        val updated =
            listOf(
                renamedSource,
                renamedTarget,
                other,
                snippet,
                settings,
                keep,
                newDuplicate,
                newSource,
                missA,
                missB,
            )
        val incremental = initial.reconcile(updated)
        val full = LinkIndex(updated)

        assertSame(other, incremental.page("other"))
        assertSame(settings, incremental.page("settings"))
        assertSame(keep, incremental.page("keep"))
        assertNull(incremental.page("dup-old"))
        assertEquals(full.pageCount, incremental.pageCount)
        assertEquals(listOf("new-dup", hex), incremental.pagesWithTitle("Renamed").map { it.id })
        assertEquals(hex, incremental.resolve("別名"))
        assertEquals(hex, incremental.resolve("id:$hex"))
        assertEquals(hex, incremental.resolve(hex))
        assertTrue(
            incremental.related("miss-a").any {
                it.page == "miss-b" && it.via == "missing:Only Missing"
            },
        )
        val targets =
            listOf(
                "別名",
                "Shared",
                "Renamed",
                "Target",
                "Missing",
                "Missing Two",
                "id:$hex",
                hex,
                "id:$attachmentId",
                "Image",
                "Settings",
                "Keep",
                "id:settings",
            )
        for (targetId in targets) {
            assertEquals(full.resolve(targetId), incremental.resolve(targetId))
            assertEquals(
                full.candidates(targetId).map { it.id },
                incremental.candidates(targetId).map { it.id },
            )
            assertEquals(full.titleCount(targetId), incremental.titleCount(targetId))
            assertEquals(
                full.pagesWithTitle(targetId).map { it.id },
                incremental.pagesWithTitle(targetId).map { it.id },
            )
        }
        for (id in updated.map { it.id } + "missing:Missing Two") {
            assertEquals(full.linksOf(id), incremental.linksOf(id))
            assertEquals(full.backlinks(id).map { it.id }, incremental.backlinks(id).map { it.id })
            assertEquals(full.related(id), incremental.related(id))
        }
    }

    @Test
    fun `settings-only metadata change is flushed before a later link delta`() {
        val source = page("source", "Source", "[[Target]]", updated = 1)
        val target = page("target", "Target", "", updated = 1)
        val settings = page("settings", "Settings", "", kinds = setOf("wiki", "folio-settings"))
        val initial = LinkIndex(listOf(source, target, settings))
        val settingsChanged =
            settings.copy(
                updatedAt = 99,
                attributes = listOf(PageAttribute("user", "daily-template", "daily")),
            )
        val afterSettings = initial.reconcile(listOf(source, target, settingsChanged))
        assertEquals("Settings", afterSettings.page("settings")?.title)

        val newSource = page("new-source", "New Source", "[[id:settings]] [[id:target]]", updated = 2)
        val updatedPages = listOf(source, target, settingsChanged, newSource)
        val incremental = afterSettings.reconcile(updatedPages)
        val full = LinkIndex(updatedPages)
        assertEquals(full.backlinks("settings").map { it.id }, incremental.backlinks("settings").map { it.id })
        assertEquals(full.backlinks("target").map { it.id }, incremental.backlinks("target").map { it.id })
        assertEquals(full.related("new-source"), incremental.related("new-source"))
        assertEquals(full.resolve("Settings"), incremental.resolve("Settings"))
    }

    @Test
    fun `changedPages converts only the changed ids`() {
        val a = JSONObject().put("content", JSONObject().put("id", "a").put("body", "one"))
        val b = JSONObject().put("content", JSONObject().put("id", "b").put("body", "two"))
        var conversions = 0
        val pages =
            changedPages(listOf("a"), mapOf("a" to a, "b" to b)) { view ->
                conversions++
                pageFrom(view)
            }
        assertEquals(listOf("a"), pages.map { it.id })
        assertEquals(1, conversions)
    }
}
