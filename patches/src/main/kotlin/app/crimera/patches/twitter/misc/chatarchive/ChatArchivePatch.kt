/*
 * Copyright (C) 2026 piko <https://github.com/crimera/piko>
 *
 * See the included NOTICE file for GPLv3 §7(b) terms that apply to this code.
 */

package app.crimera.patches.twitter.misc.chatarchive

import app.crimera.patches.twitter.misc.extension.sharedExtensionPatch
import app.crimera.patches.twitter.utils.Constants.COMPATIBILITY_X
import app.crimera.patches.twitter.utils.Constants.PATCHES_DESCRIPTOR
import app.morphe.patcher.extensions.InstructionExtensions.addInstruction
import app.morphe.patcher.extensions.InstructionExtensions.addInstructions
import app.morphe.patcher.extensions.InstructionExtensions.getInstruction
import app.morphe.patcher.extensions.InstructionExtensions.instructions
import app.morphe.patcher.extensions.InstructionExtensions.replaceInstruction
import app.morphe.patcher.patch.BytecodePatchContext
import app.morphe.patcher.patch.PatchException
import app.morphe.patcher.patch.bytecodePatch
import app.morphe.patcher.util.getReference
import com.android.tools.smali.dexlib2.AccessFlags
import com.android.tools.smali.dexlib2.Opcode
import com.android.tools.smali.dexlib2.iface.ClassDef
import com.android.tools.smali.dexlib2.iface.instruction.FiveRegisterInstruction
import com.android.tools.smali.dexlib2.iface.instruction.OneRegisterInstruction
import com.android.tools.smali.dexlib2.iface.instruction.RegisterRangeInstruction
import com.android.tools.smali.dexlib2.iface.reference.FieldReference
import com.android.tools.smali.dexlib2.iface.reference.MethodReference
import com.android.tools.smali.dexlib2.iface.reference.StringReference
import com.android.tools.smali.dexlib2.iface.reference.TypeReference

private const val ARCHIVE_CLASS = "$PATCHES_DESCRIPTOR/dm/ChatArchive;"

@Suppress("unused")
val chatArchivePatch =
    bytecodePatch(
        name = "Chat archive",
        description = "Adds Archive to X Chat's long-press menu and a list of archived chats, as newer X versions have.",
    ) {
        compatibleWith(COMPATIBILITY_X)
        dependsOn(sharedExtensionPatch)

        execute {
            val allClasses = mutableListOf<ClassDef>()
            classDefForEach { allClasses += it }

            // 1. The inbox queries (all, direct, groups, unread) read the dm_conv_previews view.
            var queries = 0
            allClasses.filter { classDef ->
                classDef.methods.any { m -> m.implementation?.instructions?.any { it.isInboxQuery() } == true }
            }.forEach { classDef ->
                val mutable = mutableClassDefBy(classDef.type)
                mutable.methods.filter { m -> m.implementation?.instructions?.any { it.isInboxQuery() } == true }.forEach { method ->
                    val start = method.instructions.indexOfFirst { it.isInboxQuery() }
                    val call = method.instructions.withIndex().firstOrNull { (i, ins) ->
                        i > start && (ins.opcode == Opcode.INVOKE_INTERFACE || ins.opcode == Opcode.INVOKE_INTERFACE_RANGE) &&
                            ins.getReference<MethodReference>()?.parameterTypes?.map { it.toString() } ==
                            listOf("Ljava/lang/Integer;", "Ljava/lang/String;", "Lkotlin/jvm/functions/Function1;", "I", "Lkotlin/jvm/functions/Function1;")
                    }?.index ?: throw PatchException("Query call not found in ${method.definingClass}->${method.name}")
                    val registers = method.getInstruction(call).argumentRegisters()
                    val (driver, id, sql) = Triple(registers[0], registers[1], registers[2])
                    // No statement cache for these: the text changes with the archive.
                    method.addInstructions(
                        call,
                        """
                            invoke-static/range {v$driver .. v$driver}, $ARCHIVE_CLASS->driver(Ljava/lang/Object;)V
                            invoke-static/range {v$sql .. v$sql}, $ARCHIVE_CLASS->sql(Ljava/lang/String;)Ljava/lang/String;
                            move-result-object v$sql
                            const/16 v$id, 0x0
                        """,
                    )
                    queries++
                }
            }
            if (queries != 4) throw PatchException("Expected 4 inbox queries, found $queries")

            // 2. The inbox row: its actions list is non-null while its long-press menu is open.
            val row = allClasses.flatMap { c -> c.methods.map { c to it } }.singleOrNull { (_, m) ->
                AccessFlags.STATIC.isSet(m.accessFlags) && m.parameterTypes.size > 15 &&
                    m.implementation?.instructions?.let { ins ->
                        ins.any { it.getReference<StringReference>()?.string == "onActionsDialogDismiss" } &&
                            ins.any { it.getReference<StringReference>()?.string == "onActionClicked" }
                    } == true
            } ?: throw PatchException("Inbox row not found")
            val rowMethod = mutableClassDefBy(row.first.type).methods.first {
                it.name == row.second.name && it.parameterTypes == row.second.parameterTypes
            }
            val listIndex = rowMethod.parameterTypes.indexOfFirst { it.toString() == "Ljava/util/List;" }
            if (listIndex < 1) throw PatchException("Inbox row actions not found")
            fun checkedRegister(label: String): Int {
                val at = rowMethod.instructions.indexOfFirst { it.getReference<StringReference>()?.string == label }
                val list = rowMethod.instructions.toList()
                val checkAt = (at until list.size).first { list[it].opcode == Opcode.INVOKE_STATIC || list[it].opcode == Opcode.INVOKE_STATIC_RANGE }
                var register = list[checkAt].argumentRegisters()[0]
                // The method copies its parameters into low registers first: follow the copy back to the parameter.
                for (i in checkAt - 1 downTo 0) {
                    val ins = list[i]
                    if (ins !is com.android.tools.smali.dexlib2.iface.instruction.TwoRegisterInstruction) continue
                    if (ins.registerA != register) continue
                    if (ins.opcode == Opcode.MOVE_OBJECT || ins.opcode == Opcode.MOVE_OBJECT_FROM16 || ins.opcode == Opcode.MOVE_OBJECT_16) {
                        register = ins.registerB
                    } else {
                        throw PatchException("Inbox row: $label register is written by ${ins.opcode}")
                    }
                }
                val parameterBase = rowMethod.implementation!!.registerCount - rowMethod.parameterTypes.size
                if (register < parameterBase) throw PatchException("Inbox row: $label is not a parameter")
                return register
            }
            val dismiss = checkedRegister("onActionsDialogDismiss")
            val action = checkedRegister("onActionClicked")
            rowMethod.addInstructions(
                0,
                """
                    invoke-static/range {v$dismiss .. v$dismiss}, $ARCHIVE_CLASS->dismissCallback(Ljava/lang/Object;)V
                    invoke-static/range {v$action .. v$action}, $ARCHIVE_CLASS->actionCallback(Ljava/lang/Object;)V
                    invoke-static/range {p${listIndex - 1} .. p$listIndex}, $ARCHIVE_CLASS->onRow(Ljava/lang/Object;Ljava/util/List;)Ljava/util/List;
                    move-result-object p$listIndex
                """,
            )

            // 3. X's own GraphQL client (as Country filter finds it), and the mute mutation's parts.
            val queryClass = allClasses.firstOrNull { classDef ->
                classDef.methods.any { m ->
                    m.name == "name" && m.parameterTypes.isEmpty() &&
                        m.implementation?.instructions?.any { it.getReference<StringReference>()?.string == "AboutProfileByScreenNameQuery" } == true
                }
            } ?: throw PatchException("AboutProfileByScreenNameQuery not found")
            val repository = allClasses.firstOrNull { classDef ->
                classDef.methods.any { m ->
                    m.implementation?.instructions?.any {
                        it.opcode == Opcode.NEW_INSTANCE && it.getReference<TypeReference>()?.type == queryClass.type
                    } == true
                } && classDef.methods.any { it.name == "<init>" && it.parameterTypes.size == 1 }
            } ?: throw PatchException("About repository not found")
            val graphqlInterface = repository.methods.first { it.name == "<init>" && it.parameterTypes.size == 1 }
                .parameterTypes.single().toString()
            val graphqlPackage = graphqlInterface.substringBeforeLast('/')
            val client = allClasses.singleOrNull { classDef ->
                graphqlInterface in classDef.interfaces && (classDef.accessFlags and AccessFlags.ABSTRACT.value) == 0 &&
                    classDef.type.substringBeforeLast('/') == graphqlPackage
            } ?: throw PatchException("GraphQL client for $graphqlInterface not found")
            mutableClassDefBy(client.type).methods.filter { it.name == "<init>" }.forEach { ctor ->
                ctor.instructions.withIndex().filter { it.value.opcode == Opcode.RETURN_VOID }.reversed().forEach { (index, _) ->
                    ctor.addInstruction(index, "invoke-static/range {p0 .. p0}, $ARCHIVE_CLASS->onGraphqlClient(Ljava/lang/Object;)V")
                }
            }

            val mute = allClasses.firstOrNull { classDef ->
                classDef.methods.any { m ->
                    m.name == "name" && m.parameterTypes.isEmpty() &&
                        m.implementation?.instructions?.any { it.getReference<StringReference>()?.string == "MuteConversationMutation" } == true
                }
            } ?: throw PatchException("MuteConversationMutation not found")
            val serialize = mute.methods.first { m ->
                m.implementation?.instructions?.any { it.getReference<StringReference>()?.string == "conversationIds" } == true
            }.implementation!!.instructions.toList()
            val nameAt = serialize.indexOfFirst { it.getReference<StringReference>()?.string == "conversationIds" }
            val writerName = serialize.drop(nameAt).first { it.opcode == Opcode.INVOKE_INTERFACE }.getReference<MethodReference>()!!.name
            val stringAdapter = serialize.drop(nameAt).first { it.opcode == Opcode.SGET_OBJECT }.getReference<FieldReference>()!!

            setPlaceholder(ARCHIVE_CLASS, "muteMutationClass", mute.type.toJavaName())
            setPlaceholder(ARCHIVE_CLASS, "writerNameMethod", writerName)
            setPlaceholder(ARCHIVE_CLASS, "stringAdapterField", stringAdapter.definingClass.toJavaName() + "." + stringAdapter.name)
        }
    }

private fun com.android.tools.smali.dexlib2.iface.instruction.Instruction.isInboxQuery(): Boolean {
    if (opcode != Opcode.CONST_STRING && opcode != Opcode.CONST_STRING_JUMBO) return false
    val s = getReference<StringReference>()?.string ?: return false
    return s.startsWith("SELECT dm_conv_previews.") && s.contains("FROM dm_conv_previews") && s.contains("LIMIT ?") &&
        !s.contains("conversation_id IN")
}

private fun com.android.tools.smali.dexlib2.iface.instruction.Instruction.argumentRegisters(): List<Int> = when (this) {
    is RegisterRangeInstruction -> (startRegister until startRegister + registerCount).toList()
    is FiveRegisterInstruction -> listOf(registerC, registerD, registerE, registerF, registerG).take(registerCount)
    else -> throw PatchException("Not an invoke: $opcode")
}

private fun String.toJavaName() = removePrefix("L").removeSuffix(";").replace('/', '.')

/** Replaces the string a placeholder method of an extension class returns. */
context(context: BytecodePatchContext)
private fun setPlaceholder(classType: String, methodName: String, value: String) {
    val method = context.mutableClassDefBy(classType).methods.firstOrNull { it.name == methodName }
        ?: throw PatchException("$classType->$methodName not found")
    val index = method.instructions.indexOfFirst { it.opcode == Opcode.CONST_STRING || it.opcode == Opcode.CONST_STRING_JUMBO }
    if (index < 0) throw PatchException("$classType->$methodName has no string")
    val register = method.getInstruction<OneRegisterInstruction>(index).registerA
    method.replaceInstruction(index, "const-string v$register, \"$value\"")
}
