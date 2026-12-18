package org.harmion.mote

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LinkPreviewTest {
    @Test
    fun findsEveryUrlAndLeavesSentencePunctuationOut() {
        val text = "資料は https://example.org/docs?id=1 と、あと (https://example.net/a_(b))。最後に http://example.com/x."
        val urls = findUrls(text)
        assertEquals(
            listOf(
                "https://example.org/docs?id=1",
                "https://example.net/a_(b)",
                "http://example.com/x",
            ),
            urls.map { it.url },
        )
        assertEquals(urls[0].url, text.substring(urls[0].start, urls[0].end))
        assertEquals("https://example.org/docs?id=1", firstUrl(text))
        assertNull(firstUrl("URL はありません"))
    }

    @Test
    fun keepsUnicodePathsAndRejectsNonHttpSchemes() {
        assertEquals(listOf("https://example.org/記事/テスト"), findUrls("https://example.org/記事/テスト を見て").map { it.url })
        assertTrue(findUrls("ftp://example.org/x content://x").isEmpty())
        assertTrue(isHttpUrl("https://example.org"))
        assertTrue(!isHttpUrl("https://"))
        assertTrue(isHttpUrl("https://user@example.org/a"))
        assertTrue(isHttpUrl("https://[::1]/"))
        assertTrue(!isHttpUrl("https://@"))
    }

    @Test
    fun stopsUrlsAtUnicodeWhitespaceAndCurlyQuotes() {
        assertEquals(listOf("https://example.org/a"), findUrls("https://example.org/a\u3000次の文").map { it.url })
        assertEquals(listOf("https://example.org/a"), findUrls("https://example.org/a\u00A0next").map { it.url })
        assertEquals(listOf("https://example.org/a"), findUrls("https://example.org/a\u200B").map { it.url })
        assertEquals(listOf("https://example.org/a"), findUrls("“https://example.org/a”").map { it.url })
    }

    @Test
    fun longCaptureSlicesDoNotSplitAUrl() {
        val url = "https://example.org/" + "a".repeat(100)
        val body = "あ".repeat(1150) + url
        val slices = threadSlices(body)
        assertEquals(listOf("あ".repeat(1150), url), slices.map { body.substring(it.start, it.end) })
    }

    @Test
    fun readsOpenGraphAndFallsBackToTitleAndTwitter() {
        val html = """
            <html><head>
              <title>Fallback &amp; title</title>
              <meta content="OG title" property="og:title">
              <meta property='og:description' content='説明&#x20;です&lt;1&gt;'>
              <meta name="og:image" content="/images/thumb.jpg">
              <meta name="description" content="ignored">
            </head></html>
        """.trimIndent()
        val meta = extractOgMeta(html, "https://example.org/page")
        assertEquals("OG title", meta?.title)
        assertEquals("説明 です<1>", meta?.description)
        assertEquals("https://example.org/images/thumb.jpg", meta?.imageUrl)
    }

    @Test
    fun usesTwitterThenTitleTagAndSkipsInsecureImage() {
        val html = """
            <html><head>
              <meta name="twitter:title" content="Twitter title">
              <meta name="twitter:description" content="Twitter description">
              <meta name="twitter:image" content="http://example.org/image.png">
            </head></html>
        """.trimIndent()
        val meta = extractOgMeta(html, "https://example.org/page")
        assertEquals("Twitter title", meta?.title)
        assertEquals("Twitter description", meta?.description)
        assertNull(meta?.imageUrl)

        val titleOnly = extractOgMeta("<title>  Only title\n</title>", "https://example.org/")
        assertEquals("Only title", titleOnly?.title)
        assertNull(titleOnly?.description)
    }

    @Test
    fun readsMetaTagsWithAngleBracketInQuotedContentAndSkipsBlankFallbacks() {
        val html = """
            <html><head>
              <title>Real title</title>
              <meta property="og:title" content="">
              <meta property="og:description" content="a > b &amp; c">
            </head></html>
        """.trimIndent()
        val meta = extractOgMeta(html, "https://example.org/page")
        assertEquals("Real title", meta?.title)
        assertEquals("a > b & c", meta?.description)

        val blankDescription = extractOgMeta(
            "<meta property='og:description' content=''><meta name='description' content='desc'>",
            "https://example.org/",
        )
        assertEquals("desc", blankDescription?.description)
    }

    @Test
    fun fallsBackToSecureTwitterImageAndResolvesRelativeUrlsAgainstUnicodeBase() {
        val html = """
            <meta property="og:image" content="http://example.org/image.png">
            <meta name="twitter:image" content="/outros/twitter.png">
        """.trimIndent()
        val meta = extractOgMeta(html, "https://example.org/記事/ページ")
        assertEquals("https://example.org/outros/twitter.png", meta?.imageUrl)

        val relative = extractOgMeta(
            "<meta property='og:image' content='/images/thumb.jpg'>",
            "https://example.org/記事/ページ",
        )
        assertEquals("https://example.org/images/thumb.jpg", relative?.imageUrl)
    }

    @Test
    fun decodesNumericAndCommonNamedEntities() {
        assertEquals(
            "AA&’\"<>…",
            decodeHtmlEntities("&#X41;&#65;&amp;&rsquo;&quot;&lt;&gt;&hellip;"),
        )
    }

    @Test
    fun noMetadataMeansNoCard() {
        assertNull(extractOgMeta("<html><body>hello</body></html>", "https://example.org/"))
    }

    @Test
    fun charsetComesFromHeaderOrMetaTag() {
        assertEquals("Shift_JIS", charsetFor("text/html; charset=Shift_JIS", ByteArray(0)).name())
        val html = "<meta charset=\"EUC-JP\">".toByteArray()
        assertEquals("EUC-JP", charsetFor("text/html", html).name())
        assertEquals("UTF-8", charsetFor(null, "<html></html>".toByteArray()).name())
    }

    @Test
    fun charsetSniffsBomAndIgnoresCharsetTextInDescriptions() {
        assertEquals(
            "UTF-16LE",
            charsetFor(null, byteArrayOf(0xFF.toByte(), 0xFE.toByte(), 0x3C, 0x00)).name(),
        )
        assertEquals(
            "UTF-8",
            charsetFor(null, byteArrayOf(0xEF.toByte(), 0xBB.toByte(), 0xBF.toByte(), 0x3C)).name(),
        )
        val contentEquiv =
            "<meta name=\"description\" content=\"charset=Shift_JIS\">" +
                "<meta http-equiv=\"Content-Type\" content=\"text/html; charset=EUC-JP\">"
        assertEquals("EUC-JP", charsetFor("text/html", contentEquiv.toByteArray()).name())
        val metaCharset =
            "<meta name=\"description\" content=\"charset=Shift_JIS\">" +
                "<meta charset=\"EUC-JP\">"
        assertEquals("EUC-JP", charsetFor(null, metaCharset.toByteArray()).name())
    }

    @Test
    fun hostOfFallsBackForUrlsUriCannotParse() {
        assertEquals("example.org", hostOf("https://example.org/a"))
        assertEquals("example.jp", hostOf("https://example.jp/記事"))
        assertEquals("example.jp", hostOf("https://user@example.jp:8443/記事"))
    }
}
