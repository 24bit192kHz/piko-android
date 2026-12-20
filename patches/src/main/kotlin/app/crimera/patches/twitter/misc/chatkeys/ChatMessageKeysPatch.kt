/*
 * Copyright (C) 2026 piko <https://github.com/crimera/piko>
 *
 * See the included NOTICE file for GPLv3 §7(b) terms that apply to this code.
 */

package app.crimera.patches.twitter.misc.chatkeys

import app.crimera.patches.twitter.misc.extension.sharedExtensionPatch
import app.crimera.patches.twitter.utils.Constants.COMPATIBILITY_X
import app.crimera.patches.twitter.utils.Constants.PATCHES_DESCRIPTOR
import app.morphe.patcher.extensions.InstructionExtensions.addInstructions
import app.morphe.patcher.extensions.InstructionExtensions.getInstruction
import app.morphe.patcher.extensions.InstructionExtensions.instructions
import app.morphe.patcher.patch.PatchException
import app.morphe.patcher.patch.bytecodePatch
import app.morphe.patcher.util.getReference
import com.android.tools.smali.dexlib2.Opcode
import com.android.tools.smali.dexlib2.iface.ClassDef
import com.android.tools.smali.dexlib2.iface.Method
import com.android.tools.smali.dexlib2.iface.instruction.FiveRegisterInstruction
import com.android.tools.smali.dexlib2.iface.instruction.OneRegisterInstruction
import com.android.tools.smali.dexlib2.iface.reference.FieldReference
import com.android.tools.smali.dexlib2.iface.reference.MethodReference
import com.android.tools.smali.dexlib2.iface.reference.StringReference

private const val EXTENSION_CLASS = "$PATCHES_DESCRIPTOR/dm/MessageKeys;"
private const val MESSAGE_EVENT = "Lcom/x/dmv2/thriftjava/MessageEvent;"
private const val EVENT_DETAIL = "Lcom/x/dmv2/thriftjava/MessageEventDetail;"
private const val CONTINUATION = "Lkotlin/coroutines/jvm/internal/ContinuationImpl;"
private const val STRING = "Ljava/lang/String;"

private fun Method.parameters() = parameterTypes.map { it.toString() }

private fun Method.hasString(text: String) = implementation?.instructions?.any {
    it.getReference<StringReference>()?.string?.contains(text) == true
} == true

@Suppress("unused")
val chatMessageKeysPatch =
    bytecodePatch(
        name = "Read messages from newer X Chat clients",
        description = "Shows X Chat messages and files sent from the web and newer apps, which encrypt each message " +
            "with its own key. Without this they are received but never appear.",
    ) {
        compatibleWith(COMPATIBILITY_X)
        dependsOn(sharedExtensionPatch)

        execute {
            val chat = mutableListOf<ClassDef>()
            classDefForEach { if (it.type.startsWith("Lcom/x/dms/")) chat += it }

            // 1. Each message event: whose it is and its id, which the message's key is made from.
            mutableClassDefBy(MESSAGE_EVENT).methods.single { it.name == "<init>" && EVENT_DETAIL in it.parameters() }.apply {
                fun parameterOf(field: String): Int {
                    val put = instructions.firstOrNull {
                        it.opcode == Opcode.IPUT_OBJECT && it.getReference<FieldReference>()?.name == field
                    } ?: throw PatchException("MessageEvent.$field not set")
                    return (put as OneRegisterInstruction).registerA
                }
                val (id, sender, detail) = listOf("message_id", "sender_id", "detail").map(::parameterOf)
                addInstructions(
                    instructions.indexOfFirst { it.opcode == Opcode.RETURN_VOID },
                    "invoke-static {v$id, v$sender, v$detail}, $EXTENSION_CLASS->onEvent(${STRING}${STRING}Ljava/lang/Object;)V",
                )
            }

            // 2. The decryption with a conversation key: try the message's own key when it fails.
            val rawOpen = chat.flatMap { c -> c.methods.map { c to it } }.singleOrNull { (_, m) ->
                m.parameters() == listOf("[B", "[B", STRING, CONTINUATION) && m.hasString("decryptMessage failed for ")
            } ?: throw PatchException("X Chat decryption not found")
            fun Method.opensWith() = implementation?.instructions?.indexOfFirst {
                val call = it.getReference<MethodReference>()
                it.opcode == Opcode.INVOKE_VIRTUAL && call?.definingClass == rawOpen.first.type &&
                    call.name == rawOpen.second.name && call.parameterTypes.map { p -> p.toString() } == rawOpen.second.parameters()
            } ?: -1
            val open = mutableClassDefBy(rawOpen.first.type).methods.singleOrNull {
                it.parameterTypes.size == 4 && it.parameters().drop(1) == listOf("[B", STRING, CONTINUATION) && it.opensWith() >= 0
            } ?: throw PatchException("X Chat decryption entry not found")
            val keyHolder = open.parameters()[0]
            val call = open.opensWith()
            val arguments = open.getInstruction<FiveRegisterInstruction>(call)
            val result = open.getInstruction<OneRegisterInstruction>(call + 1)
            if (open.getInstruction(call + 1).opcode != Opcode.MOVE_RESULT_OBJECT) throw PatchException("X Chat decryption result not found")
            open.addInstructions(
                call + 2,
                """
                    invoke-static {v${result.registerA}, v${arguments.registerD}, v${arguments.registerE}}, $EXTENSION_CLASS->open(Ljava/lang/Object;[B[B)Ljava/lang/Object;
                    move-result-object v${result.registerA}
                """,
            )

            // 3. The download of a chat file: (conversation, file hash key, conversation key, …).
            val download = chat.flatMap { c -> c.methods.map { c to it } }.singleOrNull { (_, m) ->
                !com.android.tools.smali.dexlib2.AccessFlags.STATIC.isSet(m.accessFlags) && m.parameterTypes.size > 8 &&
                    m.parameters().subList(0, 3) == listOf("Lcom/x/models/dm/XConversationId;", STRING, keyHolder)
            } ?: throw PatchException("X Chat file download not found")
            mutableClassDefBy(download.first.type).methods.single {
                it.name == download.second.name && it.parameterTypes == download.second.parameterTypes
            }.addInstructions(
                0,
                """
                    invoke-static/range {p2 .. p3}, $EXTENSION_CLASS->mediaKey(${STRING}Ljava/lang/Object;)Ljava/lang/Object;
                    move-result-object p3
                    check-cast p3, $keyHolder
                """,
            )
        }
    }
