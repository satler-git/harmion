package org.harmion.folio

import android.app.Application
import android.util.Log
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.getAndUpdate
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.emitAll
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.retryWhen
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import org.harmion.sdk.AuthorizationIdentity
import org.harmion.sdk.AuthorizationRequest
import org.harmion.sdk.CachedSubscriptionEvent
import org.harmion.folio.core.parseTemplate as coreParseTemplate
import org.harmion.folio.core.CollectionAttribute
import org.harmion.folio.core.CollectionCandidate
import org.harmion.folio.core.CollectionTerm
import org.harmion.folio.core.collectionMaxItems
import org.harmion.folio.core.selectCollection
import org.harmion.sdk.Filter
import org.harmion.sdk.HARMION_SETTINGS_KIND
import org.harmion.sdk.Harmion
import org.harmion.sdk.HarmionException
import org.harmion.sdk.HarmionSession
import org.harmion.sdk.NodeStatus
import org.harmion.sdk.Requests
import org.harmion.sdk.SaveResult
import java.time.LocalDate
import org.json.JSONObject
import org.harmion.folio.FolioViewModel.Status
import org.harmion.folio.FolioViewModel.Origin
import org.harmion.folio.FolioViewModel.Tab
import org.harmion.folio.FolioViewModel.SearchReturn
import org.harmion.folio.FolioViewModel.ReadingPosition
import org.harmion.folio.FolioViewModel.State
import org.harmion.folio.FolioViewModel.CollectionKey
import org.harmion.folio.FolioViewModel.CollectionRead

internal suspend fun FolioViewModel.readOriginal(id: String, size: Int, hash: String): ByteArray {
    val identity = requireNotNull(cachedIdentity)
    require(size in 0..10 * 1024 * 1024 && hash.matches(Regex("[0-9a-f]{64}")))
    fun matches(bytes: ByteArray) = bytes.size == size &&
        java.security.MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) } == hash
    if (_state.value.index.page(id) == null) {
        val live = requireNotNull(session)
        val attachment = pageFrom(live.get(id, identity))
        check(attachment?.kinds?.contains("attachment") == true && attachment.attributes.any {
            it.namespace == "attachment" && it.key == "hash" && it.value == hash
        })
        return live.readOriginal(id, size, identity).also {
            check(identity == cachedIdentity && live === session)
            check(matches(it))
        }
    }
    fun visible() = identity == cachedIdentity && _state.value.index.page(id)?.attributes?.any {
        it.namespace == "attachment" && it.key == "hash" && it.value == hash
    } == true
    check(visible())
    val dir = java.io.File(originalCache, "${imageScope(identity)}/$id")
    val file = android.util.AtomicFile(java.io.File(dir, hash))
    val cached = withContext(Dispatchers.IO) {
        try { file.readFully().takeIf(::matches) } catch (_: java.io.FileNotFoundException) { null }
    }
    if (cached != null) { check(visible()); return cached }
    val bytes = requireNotNull(session).readOriginal(id, size, identity)
    check(visible())
    withContext(Dispatchers.IO) {
        check(matches(bytes))
        if (dir.mkdirs() || dir.isDirectory) {
            try {
                val stream = file.startWrite()
                try { stream.write(bytes); file.finishWrite(stream) }
                catch (e: java.io.IOException) { file.failWrite(stream) }
            } catch (_: java.io.IOException) { /* The live original is still available. */ }
        }
    }
    check(visible())
    return bytes
}

internal suspend fun FolioViewModel.readLinkedContent(id: String): Page? {
    val identity = cachedIdentity ?: return null
    val live = session ?: return null
    val result = pageFrom(live.get(id, identity))
    return result?.takeIf { identity == cachedIdentity && live === session }
}

internal data class CollectionResult(val pages: List<Page>, val hidden: Int)

internal suspend fun FolioViewModel.readCollection(
    terms: List<CollectionTerm>,
    ancestors: Set<String>,
    connected: Boolean,
    emit: (CollectionResult) -> Unit,
) {
    val identity = cachedIdentity ?: return
    val condition = Requests.and(*terms.map { term ->
        when (term) {
            is CollectionTerm.Kind -> Requests.kindIs(term.name)
            is CollectionTerm.StringEquals -> Requests.attributeEquals(term.namespace, term.key, term.value)
        }
    }.toTypedArray())
    if (!connected) {
        val saved = withContext(Dispatchers.IO) { Harmion.loadSaved(getApplication(), condition) }
        if (saved?.identity == identity) {
            val result =
                withContext(Dispatchers.Default) {
                    selectCollectionPages(terms, saved.items.values.mapNotNull(::pageFrom), ancestors)
                }
            if (identity == cachedIdentity) emit(result)
        }
        return
    }
    val live = session ?: return
    val key = CollectionKey(live, identity, condition.toString())
    fun launchRead(shared: CollectionRead) {
        shared.job =
            viewModelScope.launch {
                try {
                    while (isActive) {
                        if (collectionSlots.tryAcquire()) {
                            val pagesById = HashMap<String, Page>()
                            try {
                                live.observeCached(condition, identity).collect { event ->
                                    // Convert and select off the main thread so a
                                    // page storm never stalls the UI (M-8).
                                    val next =
                                        when (event) {
                                            is CachedSubscriptionEvent.Snapshot ->
                                                withContext(Dispatchers.Default) {
                                                    pagesById.clear()
                                                    for ((id, view) in event.items) {
                                                        val page = pageFrom(view)?.takeIf { it.id == id }
                                                            ?: continue
                                                        pagesById[id] = page
                                                    }
                                                    selectCollectionPages(
                                                        terms,
                                                        pagesById.values.toList(),
                                                        ancestors,
                                                    )
                                                }
                                            is CachedSubscriptionEvent.Changes ->
                                                withContext(Dispatchers.Default) {
                                                    event.removedIds.forEach(pagesById::remove)
                                                    for (id in event.changedIds) {
                                                        val view = event.items[id] ?: continue
                                                        val page = pageFrom(view)?.takeIf { it.id == id }
                                                            ?: continue
                                                        pagesById[id] = page
                                                    }
                                                    selectCollectionPages(
                                                        terms,
                                                        pagesById.values.toList(),
                                                        ancestors,
                                                    )
                                                }
                                            else -> null
                                        }
                                    if (next != null) shared.pages.value = Result.success(next)
                                }
                            } catch (error: HarmionException) {
                                if (error.code != "http_429") throw error
                            } finally {
                                collectionSlots.release()
                            }
                        }
                        // Overflow uses paginated reads until a live slot becomes available.
                        querySlots.acquire()
                        try {
                            val items = live.queryAll(condition, identity)
                            val result =
                                withContext(Dispatchers.Default) {
                                    selectCollectionPages(
                                        terms,
                                        items.mapNotNull(::pageFrom),
                                        ancestors,
                                    )
                                }
                            shared.pages.value = Result.success(result)
                        } catch (error: HarmionException) {
                            if (error.code != "http_429") throw error
                        } finally {
                            querySlots.release()
                        }
                        delay(20_000)
                    }
                } catch (error: CancellationException) {
                    throw error
                } catch (error: Exception) {
                    shared.pages.value = Result.failure(error)
                }
            }
    }
    val read = collections.getOrPut(key) {
        CollectionRead().also { shared ->
            shared.live = live
            shared.restart = { launchRead(shared) }
            launchRead(shared)
        }
    }
    read.readers++
    try {
        read.pages.collect { result ->
            if (result != null && identity == cachedIdentity && live === session) {
                emit(result.getOrThrow())
            }
        }
    } finally {
        if (--read.readers == 0) {
            collections.remove(key)
            read.job?.cancel()
        }
    }
}

/** Cancels every in-flight collection subscription, keeping entries for foreground resume. */
internal fun stopCollectionReads(reads: Collection<FolioViewModel.CollectionRead>) {
    for (read in reads) read.job?.cancel()
}

/**
 * Restarts only collections that still have an active reader and still belong
 * to the current live session (H-6).
 */
internal fun resumeCollectionReads(
    reads: Collection<FolioViewModel.CollectionRead>,
    session: HarmionSession?,
) {
    for (read in reads) {
        if (read.readers > 0 && read.live === session && read.job?.isActive != true) {
            read.restart?.invoke()
        }
    }
}

/**
 * Applies the shared collection rules to pages already matched by the node:
 * exclude Folio settings, sort by Content ID, drop ancestors, and cap at
 * [collectionMaxItems] while reporting the hidden count.
 */
internal fun selectCollectionPages(
    terms: List<CollectionTerm>,
    pages: List<Page>,
    ancestors: Set<String>,
): CollectionResult {
    val candidates =
        pages
            .filterNot { HARMION_SETTINGS_KIND in it.kinds }
            .map { page ->
                CollectionCandidate(
                    page.id,
                    page.kinds.toList(),
                    page.attributes.map { attribute ->
                        CollectionAttribute(
                            attribute.namespace,
                            attribute.key,
                            attribute.value,
                            attribute.values,
                        )
                    },
                )
            }
    val selection = selectCollection(terms, candidates, ancestors.toList(), collectionMaxItems())
    val byId = pages.associateBy(Page::id)
    return CollectionResult(selection.ids.mapNotNull(byId::get), selection.hidden)
}

internal fun FolioViewModel.pruneImages(editingPage: String?) {
    val unused = pendingImages.unused(pendingDrafts.values, editingPage)
    if (unused.isNotEmpty()) viewModelScope.launch(Dispatchers.IO) {
        unused.forEach(pendingImages::delete)
    }
}

internal suspend fun FolioViewModel.pendingOriginal(pageId: String, imageId: String): PickedImage? {
    val identity = cachedIdentity ?: return null
    val image = pendingImages.find(imageId) ?: return null
    if (image.scope != imageScope(identity) || _state.value.index.page(pageId) == null) return null
    return withContext(Dispatchers.IO) {
        try { pendingImages.read(image) } catch (_: java.io.FileNotFoundException) { null }
    }?.takeIf { identity == cachedIdentity && _state.value.index.page(pageId) != null }
}

internal suspend fun FolioViewModel.stageOriginal(pageId: String, image: PickedImage): String {
    val identity = requireNotNull(cachedIdentity)
    require(_state.value.open == pageId)
    val ref = StagedImage(imageScope(identity), pageId, Requests.randomIdHex())
    try {
        withContext(Dispatchers.IO) { pendingImages.stage(ref, image) }
        check(cachedIdentity == identity && _state.value.open == pageId)
    } catch (e: Throwable) {
        withContext(Dispatchers.IO + NonCancellable) { pendingImages.delete(ref) }
        throw e
    }
    pendingImages.track(ref)
    return ref.id
}

internal fun FolioViewModel.wikiCondition() = Requests.kindIs(WIKI)
