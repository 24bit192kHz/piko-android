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
import app.morphe.patcher.extensions.InstructionExtensions.addInstructionsWithLabels
import app.morphe.patcher.util.smali.ExternalLabel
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
import com.android.tools.smali.dexlib2.iface.instruction.TwoRegisterInstruction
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

            // 4. The inbox filter menu (All, Unread, ..., Requests): Piko's "Archived chats" row after Requests.
            fun ClassDef.prints(text: String) = methods.any { m ->
                m.name == "toString" && m.implementation?.instructions?.any { it.getReference<StringReference>()?.string == text } == true
            }
            val state = allClasses.singleOrNull { it.prints("InboxCategoryDropdownState(selectedCategory=") }
                ?: throw PatchException("Inbox filter menu state not found")
            val stateCtor = mutableClassDefBy(state.type).methods.singleOrNull {
                it.name == "<init>" && it.parameterTypes.size == 3 && it.parameterTypes[1].toString() == "Z" &&
                    it.parameterTypes[2].toString() == "Ljava/util/List;"
            } ?: throw PatchException("Inbox filter menu state constructor not found in ${state.type}")
            // ConvListCategory (All, Unread, Groups, OneOnOne, Requests) and InboxCategoryDropdownEvent, by shape.
            val categoryType = stateCtor.parameterTypes[0].toString()
            val eventType = allClasses.singleOrNull { it.prints("DismissRequested") && it.type.startsWith("Lcom/x/dms/components/convlist/") }
                ?.superclass ?: throw PatchException("Inbox filter menu events not found")
            stateCtor.addInstructions(
                0,
                """
                    invoke-static/range {p3 .. p3}, $ARCHIVE_CLASS->menuItems(Ljava/util/List;)Ljava/util/List;
                    move-result-object p3
                """,
            )
            var handlers = 0
            allClasses.filter { c -> c.methods.any { it.name == "onEvent" && it.parameterTypes.map(Any::toString) == listOf(eventType) && it.implementation != null } }
                .forEach { c ->
                    mutableClassDefBy(c.type).methods.filter { it.name == "onEvent" && it.parameterTypes.map(Any::toString) == listOf(eventType) && it.implementation != null }
                        .forEach { m ->
                            m.addInstructions(
                                0,
                                """
                                    invoke-static/range {p1 .. p1}, $ARCHIVE_CLASS->dropdownEvent(Ljava/lang/Object;)Ljava/lang/Object;
                                    move-result-object p1
                                    check-cast p1, $eventType
                                """,
                            )
                            handlers++
                        }
                }
            if (handlers != 1) throw PatchException("Expected 1 inbox filter menu handler, found $handlers")

            val labelMethod = allClasses.flatMap { c -> c.methods.map { c to it } }.singleOrNull { (_, m) ->
                AccessFlags.STATIC.isSet(m.accessFlags) && m.returnType == "Ljava/lang/String;" &&
                    m.parameterTypes.map(Any::toString) == listOf(categoryType, "Landroidx/compose/runtime/Composer;")
            } ?: throw PatchException("Inbox category label not found")
            val labelRef = "${labelMethod.first.type}->${labelMethod.second.name}"
            val label = mutableClassDefBy(labelMethod.first.type).methods.singleOrNull {
                it.name == labelMethod.second.name && it.parameterTypes.map(Any::toString) == labelMethod.second.parameterTypes.map(Any::toString)
            } ?: throw PatchException("Inbox category label method not found")
            label.addInstructionsWithLabels(
                0,
                """
                    invoke-static {}, $ARCHIVE_CLASS->label()Ljava/lang/String;
                    move-result-object v0
                    if-eqz v0, :x_label
                    return-object v0
                """,
                ExternalLabel("x_label", label.getInstruction(0)),
            )
            // A menu row's text is drawn in a lambda of the row, from its action's category: the action is
            // handed over where the category is read from it (Piko's row has Requests' category). The
            // menu button and the others read the selected category: those ask for the button's label.
            var rowCallers = 0
            var otherCallers = 0
            allClasses.filter { c -> c.methods.any { m -> m.implementation?.instructions?.any { it.isCallTo(labelRef) } == true } }.forEach { c ->
                mutableClassDefBy(c.type).methods.filter { m -> m.implementation?.instructions?.any { it.isCallTo(labelRef) } == true }.forEach { m ->
                    val list = m.instructions.toList()
                    list.withIndex().filter { it.value.isCallTo(labelRef) }.map { it.index }.reversed().forEach { i ->
                        val category = list[i].argumentRegisters()[0]
                        val source = (i - 1 downTo 0).firstOrNull { j ->
                            val ins = list[j]
                            ins is OneRegisterInstruction && ins.registerA == category && !ins.opcode.name.startsWith("INVOKE")
                        }
                        val read = source?.let { list[it] }
                        val field = read?.takeIf { it.opcode == Opcode.IGET_OBJECT }?.getReference<FieldReference>()
                        if (field != null && field.type == categoryType && field.definingClass != state.type) {
                            val owner = (read as TwoRegisterInstruction).registerB
                            m.addInstruction(source, "invoke-static/range {v$owner .. v$owner}, $ARCHIVE_CLASS->menuAction(Ljava/lang/Object;)V")
                            rowCallers++
                        } else {
                            m.addInstruction(i, "invoke-static {}, $ARCHIVE_CLASS->pill()V")
                            otherCallers++
                        }
                    }
                }
            }
            if (rowCallers < 1 || otherCallers < 1) throw PatchException("Inbox category label callers: rows $rowCallers, others $otherCallers")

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

private fun com.android.tools.smali.dexlib2.iface.instruction.Instruction.isCallTo(ref: String): Boolean {
    if (opcode != Opcode.INVOKE_STATIC && opcode != Opcode.INVOKE_STATIC_RANGE) return false
    val m = getReference<MethodReference>() ?: return false
    return "${m.definingClass}->${m.name}" == ref && m.parameterTypes.size == 2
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
