/*
 * Copyright (C) 2026 piko <https://github.com/crimera/piko>
 *
 * See the included NOTICE file for GPLv3 §7(b) terms that apply to this code.
 */

package app.crimera.patches.twitter.misc.stickers

import app.crimera.patches.twitter.misc.extension.sharedExtensionPatch
import app.crimera.patches.twitter.utils.Constants.COMPATIBILITY_X
import app.crimera.patches.twitter.utils.Constants.PATCHES_DESCRIPTOR
import app.morphe.patcher.Fingerprint
import app.morphe.patcher.extensions.InstructionExtensions.addInstruction
import app.morphe.patcher.extensions.InstructionExtensions.addInstructions
import app.morphe.patcher.extensions.InstructionExtensions.addInstructionsWithLabels
import app.morphe.patcher.extensions.InstructionExtensions.getInstruction
import app.morphe.patcher.extensions.InstructionExtensions.instructions
import app.morphe.patcher.patch.PatchException
import app.morphe.patcher.patch.bytecodePatch
import app.morphe.patcher.util.getReference
import app.morphe.patcher.util.proxy.mutableTypes.MutableMethod
import app.morphe.patcher.util.smali.ExternalLabel
import com.android.tools.smali.dexlib2.Opcode
import com.android.tools.smali.dexlib2.iface.instruction.FiveRegisterInstruction
import com.android.tools.smali.dexlib2.iface.reference.FieldReference
import com.android.tools.smali.dexlib2.iface.reference.MethodReference
import com.android.tools.smali.dexlib2.iface.reference.StringReference

private const val EXTENSION_CLASS = "$PATCHES_DESCRIPTOR/Stickers;"
private const val JSON_STICKER = "Lcom/twitter/model/json/media/stickers/JsonSticker;"
private const val TAB_LAYOUT = "Lcom/twitter/android/media/imageeditor/stickers/StickerTabLayout;"
private const val OBJECT_BUILDER = "Lcom/twitter/util/object/o;"

// Memory and disk budget of the sticker image cache. X gives stickers no memory cache and 10 MB on disk,
// while the catalog's ~3,700 images take ~35 MB at 1x and ~100 MB at 2x, so they kept being dropped and
// downloaded again.
private const val MEMORY_BYTES = 24 * 1024 * 1024
private const val DISK_BYTES = 256 * 1024 * 1024

/** X's media manager, which builds every image cache ("photos", "stickers_disk", "hashflags"…). */
private object MediaManagerFingerprint : Fingerprint(
    name = "<init>",
    strings = listOf("stickers_disk", "hashflags", "gif_disk"),
)

/** Builds X's "recently_used" category from the saved ids, in the order of the set it gets. */
private object RecentCategoryFingerprint : Fingerprint(
    strings = listOf("recently_used"),
    parameters = listOf("L", "Ljava/util/LinkedHashSet;"),
    returnType = "L",
)

@Suppress("unused")
val stickerCachePatch =
    bytecodePatch(
        name = "Sticker cache and recents",
        description = "The photo sticker picker opens from the device instead of downloading the catalog every " +
            "time, keeps sticker images cached, and shows recently used stickers on the first tab.",
    ) {
        compatibleWith(COMPATIBILITY_X)
        dependsOn(sharedExtensionPatch)

        execute {
            // 1. Catalog never reached the database. Emoji stickers come without background_color, the column is
            // NOT NULL, the insert fails and X throws the whole saved catalog away, so every picker open fetched
            // stickerprovider/catalog.json again. X already defaults the dominant colour to ""; do the same here.
            val toModel = mutableClassDefBy(JSON_STICKER).methods.firstOrNull {
                it.returnType == OBJECT_BUILDER && it.parameterTypes.isEmpty()
            } ?: throw PatchException("JsonSticker model conversion not found")
            toModel.addInstructionsWithLabels(
                0,
                """
                iget-object v0, p0, $JSON_STICKER->d:Ljava/lang/String;
                if-nez v0, :has_background
                const-string v0, ""
                iput-object v0, p0, $JSON_STICKER->d:Ljava/lang/String;
                """,
                ExternalLabel("has_background", toModel.getInstruction(0)),
            )

            // 2. Image cache sizes for the "stickers" fetcher.
            val manager = MediaManagerFingerprint.method
            val instructions = manager.instructions.toList()
            val diskName = instructions.indexOfFirst { it.stringValue() == "stickers_disk" }
            if (diskName < 0) throw PatchException("stickers_disk not found")
            // Disk: o(Context, "stickers_disk", version, maxBytes) — the next constructor call after the name;
            // its registers are {this, context, name, version, maxBytes}.
            val diskInit = (diskName + 1 until instructions.size).firstOrNull {
                instructions[it].opcode == Opcode.INVOKE_DIRECT &&
                    instructions[it].getReference<MethodReference>()?.let { ref ->
                        ref.name == "<init>" && ref.parameterTypes.size == 4 && ref.parameterTypes[1] == "Ljava/lang/String;"
                    } == true
            } ?: throw PatchException("stickers_disk cache constructor not found")
            // Memory: the last LRU constructor u(int maxSize, sizer) before the disk cache.
            val memoryInit = (diskName - 1 downTo 0).firstOrNull {
                instructions[it].opcode == Opcode.INVOKE_DIRECT &&
                    instructions[it].getReference<MethodReference>()?.let { ref ->
                        ref.name == "<init>" && ref.parameterTypes.size == 2 && ref.parameterTypes[0] == "I"
                    } == true
            } ?: throw PatchException("stickers memory cache constructor not found")
            // Later index first so the earlier one keeps its place.
            manager.setIntArgument(diskInit, (instructions[diskInit] as FiveRegisterInstruction).registerG, DISK_BYTES)
            manager.setIntArgument(memoryInit, (instructions[memoryInit] as FiveRegisterInstruction).registerD, MEMORY_BYTES)

            // 3. Recently used first. X has this layout behind flags nobody turns on: StickerTabLayout.V0
            // (setShouldShowRecentlyUsedFirstIfExists) and the pager adapter's final field "e".
            val tabLayout = mutableClassDefBy(TAB_LAYOUT)
            val recentFlag = tabLayout.methods.first { it.name == "setShouldShowRecentlyUsedFirstIfExists" }
                .instructions.first { it.opcode == Opcode.IPUT_BOOLEAN }.getReference<FieldReference>()!!
            val setup = tabLayout.methods.first { it.name == "setupWithViewPager" }
            setup.addInstructions(
                0,
                """
                const/4 v0, 0x1
                iput-boolean v0, p0, $recentFlag
                """,
            )
            val adapterType = setup.instructions.first { it.opcode == Opcode.CHECK_CAST }
                .getReference<com.android.tools.smali.dexlib2.iface.reference.TypeReference>()!!.type
            val adapter = mutableClassDefBy(adapterType)
            val adapterInit = adapter.methods.firstOrNull {
                it.name == "<init>" && it.parameterTypes.size == 5 && it.parameterTypes[1] == "Ljava/util/List;"
            } ?: throw PatchException("Sticker pager adapter constructor not found")
            val recentFirst = adapterInit.instructions.first {
                it.opcode == Opcode.IPUT_BOOLEAN
            }.getReference<FieldReference>()!!
            val end = adapterInit.instructions.indexOfLast { it.opcode == Opcode.RETURN_VOID }
            // Only when there is a recent category: X's recent-first page mapping has no empty case. The constructor
            // has no local registers, so the result goes into p1 (the Context, not read after this point).
            adapterInit.addInstructions(
                end,
                """
                invoke-static/range {p2 .. p2}, $EXTENSION_CLASS->hasRecent(Ljava/util/List;)Z
                move-result p1
                iput-boolean p1, p0, $recentFirst
                """,
            )

            // 4. Newest recent sticker first (X lists them oldest first).
            RecentCategoryFingerprint.method.addInstructions(
                0,
                """
                invoke-static/range {p1 .. p1}, $EXTENSION_CLASS->newestFirst(Ljava/util/LinkedHashSet;)Ljava/util/LinkedHashSet;
                move-result-object p1
                """,
            )
        }
    }

private fun com.android.tools.smali.dexlib2.iface.instruction.Instruction.stringValue(): String? =
    if (opcode == Opcode.CONST_STRING || opcode == Opcode.CONST_STRING_JUMBO) {
        getReference<StringReference>()?.string
    } else {
        null
    }

/** Loads [value] into [register] for the call at [index] only, then puts back the constant it held before. */
private fun MutableMethod.setIntArgument(index: Int, register: Int, value: Int) {
    val before = instructions.subList(0, index).indexOfLast {
        (it.opcode == Opcode.CONST_4 || it.opcode == Opcode.CONST_16 || it.opcode == Opcode.CONST ||
            it.opcode == Opcode.CONST_HIGH16) &&
            (it as com.android.tools.smali.dexlib2.iface.instruction.OneRegisterInstruction).registerA == register
    }
    if (before < 0) throw PatchException("No constant for v$register before index $index")
    val original = (getInstruction(before) as com.android.tools.smali.dexlib2.iface.instruction.WideLiteralInstruction).wideLiteral
    addInstruction(index + 1, "const v$register, $original")
    addInstruction(index, "const v$register, $value")
}
