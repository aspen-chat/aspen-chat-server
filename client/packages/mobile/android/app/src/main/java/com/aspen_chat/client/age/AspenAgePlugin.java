package com.aspen_chat.client.age;

import com.getcapacitor.JSObject;
import com.getcapacitor.Plugin;
import com.getcapacitor.PluginCall;
import com.getcapacitor.PluginMethod;
import com.getcapacitor.annotation.CapacitorPlugin;
import com.google.android.play.agesignals.AgeSignalsManagerFactory;
import com.google.android.play.agesignals.AgeSignalsRequest;

/**
 * What the device says of its user's age (`AspenAge` in the app's `src/api/ageGate.ts`, which
 * iOS's plugin of the same name answers too), through Play Age Signals. Nothing is kept: the app
 * asks each time it starts.
 */
@CapacitorPlugin(name = "AspenAge")
public class AspenAgePlugin extends Plugin {

    /** The youngest age that may use Aspen. */
    static final int ADULT = 18;

    /**
     * The signal a result's age band gives, judged by its lower bound alone: `minor` when it is
     * below {@link #ADULT}, `adult` when it is not, and `none` when Play gives none, whether no
     * law asks for one where the user is or they have not shared it.
     */
    static String signal(Integer ageLower) {
        if (ageLower == null) {
            return "none";
        }
        return ageLower < ADULT ? "minor" : "adult";
    }

    /**
     * Answers `{ signal }`. A device without Play, an app not installed from it, or any other
     * failure answers `none`, as a device that reports no age does.
     */
    @PluginMethod
    public void check(PluginCall call) {
        try {
            AgeSignalsManagerFactory.create(getContext())
                .checkAgeSignals(AgeSignalsRequest.builder().build())
                .addOnSuccessListener(result -> answer(call, signal(result.ageLower())))
                .addOnFailureListener(error -> answer(call, "none"));
        } catch (RuntimeException error) {
            answer(call, "none");
        }
    }

    private static void answer(PluginCall call, String signal) {
        JSObject answer = new JSObject();
        answer.put("signal", signal);
        call.resolve(answer);
    }
}
