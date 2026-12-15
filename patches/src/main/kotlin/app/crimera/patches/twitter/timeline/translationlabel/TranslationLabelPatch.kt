/*
 * Copyright (C) 2026 piko <https://github.com/crimera/piko>
 *
 * See the included NOTICE file for GPLv3 §7(b) terms that apply to this code.
 */

package app.crimera.patches.twitter.timeline.translationlabel

import app.crimera.patches.twitter.utils.Constants.COMPATIBILITY_X
import app.morphe.patcher.extensions.InstructionExtensions.instructions
import app.morphe.patcher.extensions.InstructionExtensions.replaceInstruction
import app.morphe.patcher.patch.PatchException
import app.morphe.patcher.patch.bytecodePatch
import app.morphe.patcher.util.getReference
import com.android.tools.smali.dexlib2.Opcode
import com.android.tools.smali.dexlib2.iface.instruction.FiveRegisterInstruction
import com.android.tools.smali.dexlib2.iface.reference.MethodReference

private const val BINDER = "Lcom/twitter/tweetview/core/ui/translation/AutoTranslatedTweetViewDelegateBinder;"
private const val COMBINE_LATEST =
    "Lio/reactivex/n;->combineLatest(Lio/reactivex/r;Lio/reactivex/r;Lio/reactivex/functions/c;)Lio/reactivex/n;"

// X reads a post's "Translated from <language>" line from the row state with withLatestFrom(post), so it only
// updates when the row's own state changes. A recycled row then keeps the language of the post it showed
// before, while the translated text (combineLatest) follows the new post. combineLatest takes the same
// three registers, so the call is swapped in place; the distinctUntilChanged after it still drops repeats.
@Suppress("unused")
val translationLabelPatch =
    bytecodePatch(
        name = "Fix translation language label",
        description = "The \"Translated from\" line names the language of the post it sits on, not of a post shown earlier in that row.",
    ) {
        compatibleWith(COMPATIBILITY_X)

        execute {
            val method = mutableClassDefBy(BINDER).methods.firstOrNull { m ->
                m.returnType == "Lio/reactivex/disposables/c;" && m.parameterTypes.size == 2 &&
                    m.implementation?.instructions?.any { it.isWithLatestFrom() } == true
            } ?: throw PatchException("AutoTranslatedTweetViewDelegateBinder bind method not found")

            val hits = method.instructions.withIndex().filter { it.value.isWithLatestFrom() }.map { it.index }
            hits.forEach { index ->
                val call = method.instructions[index] as FiveRegisterInstruction
                if (call.registerCount != 3) throw PatchException("withLatestFrom with ${call.registerCount} registers")
                method.replaceInstruction(
                    index,
                    "invoke-static {v${call.registerC}, v${call.registerD}, v${call.registerE}}, $COMBINE_LATEST",
                )
            }
        }
    }

private fun com.android.tools.smali.dexlib2.iface.instruction.Instruction.isWithLatestFrom(): Boolean {
    if (opcode != Opcode.INVOKE_VIRTUAL) return false
    val ref = getReference<MethodReference>() ?: return false
    return ref.definingClass == "Lio/reactivex/n;" && ref.name == "withLatestFrom" && ref.parameterTypes.size == 2
}
