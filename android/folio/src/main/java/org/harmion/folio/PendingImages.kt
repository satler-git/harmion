package org.harmion.folio

import android.util.AtomicFile
import org.harmion.sdk.AuthorizationIdentity
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.security.MessageDigest

private val imageKey = Regex("[0-9a-f]{64}")

/** Location and authorization of the bytes needed to publish one draft reference. */
data class StagedImage(val scope: String, val page: String, val id: String) {
    init { require(listOf(scope, page, id).all(imageKey::matches)) }
}

internal fun imageScope(identity: AuthorizationIdentity): String {
    val key = listOf(identity.clusterId, identity.nodeId, identity.clientId).joinToString("/")
    return MessageDigest.getInstance("SHA-256").digest(key.toByteArray()).joinToString("") { "%02x".format(it) }
}

internal class PendingImages(private val root: File) {
    // The view model owns this index on Main. File reads/writes run on IO.
    private val staged = mutableMapOf<String, StagedImage>()

    fun restore() {
        for (scope in root.listFiles().orEmpty().filter { imageKey.matches(it.name) }) {
            for (page in scope.listFiles().orEmpty().filter { imageKey.matches(it.name) }) {
                for (file in page.listFiles().orEmpty()) {
                    val id = file.name.removeSuffix(".bak")
                    if (imageKey.matches(id)) track(StagedImage(scope.name, page.name, id))
                }
            }
        }
    }

    fun track(image: StagedImage) { staged[image.id] = image }
    fun find(id: String): StagedImage? = staged[id]

    fun references(text: String?, known: List<StagedImage> = emptyList()): List<StagedImage> {
        if (text == null || (staged.isEmpty() && known.isEmpty())) return emptyList()
        val required = known.associateBy { it.id }
        return parseLinks(text).mapNotNull { link ->
            val id = link.id?.substringBefore('#')?.trim() ?: return@mapNotNull null
            staged[id] ?: required[id]
        }.distinctBy { it.id }
    }

    fun release(images: Collection<StagedImage>) = images.filter { staged.remove(it.id, it) }

    fun unused(drafts: Collection<Draft>, editingPage: String?): List<StagedImage> {
        val keep = drafts.flatMap { it.images }.mapTo(mutableSetOf()) { it.id }
        return release(staged.values.filter { it.page != editingPage && it.id !in keep })
    }

    private fun file(image: StagedImage) = File(root, "${image.scope}/${image.page}/${image.id}")

    fun delete(image: StagedImage) { AtomicFile(file(image)).delete() }

    fun stage(ref: StagedImage, image: PickedImage) {
        require(image.name.toByteArray().size in 1..1024)
        val target = file(ref)
        val directory = requireNotNull(target.parentFile)
        check(directory.mkdirs() || directory.isDirectory)
        val file = AtomicFile(target)
        val stream = file.startWrite()
        try {
            val data = DataOutputStream(stream)
            data.writeUTF(image.name)
            data.writeUTF(image.media)
            data.write(image.bytes)
            file.finishWrite(stream)
        } catch (e: Throwable) {
            file.failWrite(stream)
            throw e
        }
    }

    fun read(image: StagedImage): PickedImage = DataInputStream(AtomicFile(file(image)).openRead()).use {
        PickedImage(it.readUTF(), it.readUTF(), it.readBytes())
    }
}
