package com.aspen_chat.client.call

import android.Manifest
import android.content.Context
import android.content.pm.ServiceInfo
import android.graphics.Rect
import android.net.Uri
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import com.aspen_chat.client.MainActivity
import com.aspen_chat.client.call.CallTestSupport.argument
import com.aspen_chat.client.call.CallTestSupport.browserInbound
import com.aspen_chat.client.call.CallTestSupport.browserVideoFrames
import com.aspen_chat.client.call.CallTestSupport.http
import com.aspen_chat.client.call.CallTestSupport.sha256
import com.aspen_chat.client.files.DocumentSink
import com.aspen_chat.client.files.FileRegistry
import com.aspen_chat.client.push.PushStore
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.regex.Pattern
import kotlin.math.roundToInt
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith

/**
 * The web view's bridge to the call engine, through the app's own page: `MainActivity` is
 * launched, which loads the web shell with `AspenCallPlugin` registered, and the test drives
 * `Capacitor.registerPlugin("AspenCall")` from the page's JavaScript, as the app's `NativeCall`
 * does. It reads a snapshot, joins a channel's call against a real deployment and watches the
 * engine's snapshots reach the page in revision order up to `connected`, moves the call to the
 * loudspeaker (and the earpiece, where the device has one) and watches the `routes` events say so
 * while Telecom's current endpoint changes, mutes and unmutes, drives the video: lists the
 * cameras, turns the camera on and sees its source in the snapshots, reports a hole for the
 * preview and hears its shape back while the surface view behind the page draws it in that hole,
 * moves to the other camera, watches a second participant's camera from a browser and hears its
 * shape, enters the picture-in-picture mode on it and hears `pip`, has malformed video commands
 * refused by name, turns the camera off, accepts a file the browser offers into a document
 * `FileRegistry` holds and sees the transfer complete in the snapshot's `files` with the bytes
 * offered, shares the screen (accepting the system's media projection dialog, another app's
 * window, through UI Automator) and sees its sources go on the
 * capture connection with the service of the projection's kind, hears the preview's shape, has
 * the browser decode the share and receive its sound, stops it (its factory going only once the
 * engine has closed the capture connection, the call going on), shares and stops it again, has a
 * declined dialog rejected as `denied`, and leaves. `scripts/check_mobile_call.py --platform android` runs it with
 * `CallEngineTest` and gives it the same arguments; without them it is skipped.
 */
@RunWith(AndroidJUnit4::class)
class AspenCallPluginTest {
    private lateinit var context: Context
    private lateinit var store: PushStore
    private var keptPushState: String? = null
    private var scenario: ActivityScenario<MainActivity>? = null
    private var runs = 0
    private var helper: String? = null

    @Before
    fun setUp() {
        context = InstrumentationRegistry.getInstrumentation().targetContext
        store = PushStore(context)
        val automation = InstrumentationRegistry.getInstrumentation().uiAutomation
        automation.grantRuntimePermission(context.packageName, Manifest.permission.RECORD_AUDIO)
        automation.grantRuntimePermission(context.packageName, Manifest.permission.CAMERA)
        automation.grantRuntimePermission(context.packageName, Manifest.permission.POST_NOTIFICATIONS)
    }

    @After
    fun tearDown() {
        val kept = keptPushState
        if (kept != null) store.save(kept) else store.remove()
        helper?.let { http("POST", "$it/second-participant/leave") }
        scenario?.close()
    }

    @Test
    fun snapshotsAndRoutesCrossTheBridge() {
        val api = argument("ASPEN_CALL_API")
        val channel = argument("ASPEN_CALL_CHANNEL")
        val user = argument("ASPEN_CALL_USER_ID")
        val refreshToken = argument("ASPEN_CALL_REFRESH_TOKEN")
        val helper = argument("ASPEN_CALL_HELPER")
        this.helper = helper

        // The account as the web view keeps it on sign-in, with a session token the deployment
        // refuses, so the first request goes through the renewal.
        keptPushState = store.load()
        val account = JSONObject()
            .put("subscription", "call-plugin-test")
            .put("origin", api)
            .put("userId", user)
            .put("refreshToken", refreshToken)
            .put("sessionToken", "stale-session-token")
            .put("keys", JSONObject().put("privateKey", JSONObject().put("d", "AA")).put("publicKey", "AA").put("auth", "AA"))
        // Another account at the same deployment, kept first, with a session of its own: an
        // engine that found its account by the deployment alone would act as this one.
        val otherAccount = JSONObject()
            .put("subscription", "call-plugin-test-other")
            .put("origin", api)
            .put("userId", "$user-other")
            .put("refreshToken", "other-refresh-token")
            .put("sessionToken", "other-session-token")
            .put("keys", JSONObject().put("privateKey", JSONObject().put("d", "AA")).put("publicKey", "AA").put("auth", "AA"))
        store.save(JSONObject().put("version", 1).put("accounts", JSONArray().put(otherAccount).put(account)).toString())

        scenario = ActivityScenario.launch(MainActivity::class.java)
        awaitTrue("the page's Capacitor is up", 60) { evaluate("typeof window.Capacitor?.registerPlugin") == "\"function\"" }
        assertEquals("\"ready\"", evaluate(RECORDER))

        // A fresh snapshot, for a page that slept: the engine's idle state as its JSON, numbered,
        // of this account.
        val published = run("state", JSONObject().put("origin", api).put("userId", user))
        assertEquals(api, published.getString("origin"))
        assertEquals(user, published.getString("userId"))
        // The other account on the deployment has an engine of its own, and its snapshots name it.
        val another = run("state", JSONObject().put("origin", api).put("userId", "$user-other"))
        assertEquals("$user-other", another.getString("userId"))
        assertNotSame(
            "two accounts on one deployment share no engine",
            CallEngines.existing(CallAccount(api, user)),
            CallEngines.existing(CallAccount(api, "$user-other")),
        )
        val idle = JSONObject(published.getString("state"))
        assertEquals("idle", idle.getString("status"))
        assertEquals(0L, idle.getLong("revision"))
        assertTrue(idle.isNull("channel"))
        assertEquals(false, idle.getJSONObject("grants").getBoolean("speak"))
        assertEquals(0, idle.getJSONArray("participants").length())
        for (key in listOf("errorKind", "error", "retryAfterSeconds", "stateRefused", "endedReason", "session", "user")) {
            assertTrue("$key is null in $idle", idle.isNull(key))
        }

        // Outside a call Telecom lists no routes; the device says whether it has an earpiece.
        val before = run("routes", JSONObject())
        assertEquals(0, before.getJSONArray("routes").length())
        val hasReceiver = before.getBoolean("hasReceiver")
        assertTrue(before.isNull("chosen"))

        // A command the plugin cannot read is refused by name.
        assertTrue(refusal("setUserVolume", JSONObject().put("origin", api).put("userId", user).put("user", "u").put("source", "video").put("gain", 1)).contains("source"))
        assertTrue(refusal("sessionEnded", JSONObject().put("origin", api).put("userId", user).put("session", "s").put("channel", "c").put("reason", "bored")).contains("reason"))
        assertTrue(refusal("state", JSONObject().put("origin", "not a url")).contains("origin"))
        assertTrue(refusal("state", JSONObject().put("origin", api)).contains("userId"))
        assertTrue(refusal("setRoute", JSONObject().put("kind", "car")).contains("kind"))

        // The join: the engine's snapshots reach the page as it connects, Telecom holding the call.
        val statesBefore = states().length()
        run("join", JSONObject().put("origin", api).put("userId", user).put("channel", channel).put("name", "Bridge test"))
        val joining = untilState("the join's snapshot reaches the page", 15) { it.getString("status") == "joining" && it.optString("channel") == channel }
        assertEquals(api, joining.getString("origin"))
        val connected = untilState("the connected snapshot reaches the page", 40) { it.getString("status") == "connected" && it.optString("channel") == channel }
        assertEquals(user, connected.getString("user"))
        assertTrue(connected.getJSONObject("grants").getBoolean("speak"))
        assertTrue(connected.getLong("revision") > joining.getLong("revision"))

        // The routes are the call's (Telecom's, or the device's until Telecom lists them): moving
        // to the loudspeaker shows in the `routes` events and in the current route Telecom
        // confirms; the earpiece again where there is one.
        val routes = untilRoutes("the call's routes are listed", 15) { it.getJSONArray("routes").length() > 0 }
        val kinds = kindsOf(routes)
        assertTrue("the loudspeaker is a route: $kinds", kinds.contains("loudspeaker"))
        run("setRoute", JSONObject().put("kind", "loudspeaker"))
        untilRoutes("the call moves to the loudspeaker", 15) { current(it) == "loudspeaker" && it.optString("chosen") == "loudspeaker" }
        var moved = "the loudspeaker"
        if (hasReceiver && kinds.contains("receiver")) {
            run("setRoute", JSONObject().put("kind", "receiver"))
            untilRoutes("the call moves back to the earpiece", 15) { current(it) == "receiver" }
            moved += " and back to the receiver"
        }
        run("clearRoute", JSONObject())
        untilRoutes("the choice is let go", 5) { it.isNull("chosen") }

        // Muting shows at once; unmuting waits for the server's word.
        run("setMuted", JSONObject().put("origin", api).put("userId", user).put("muted", true))
        untilState("the mute reaches the page", 10) { it.getBoolean("muted") }
        run("setMuted", JSONObject().put("origin", api).put("userId", user).put("muted", false))
        untilState("the unmute reaches the page", 15) { it.getLong("revision") > connected.getLong("revision") && !it.getBoolean("muted") && it.getString("status") == "connected" }

        // Video through the bridge. The cameras, as Camera2 lists the emulator's, each facing a way.
        val listedCameras = run("cameras", JSONObject()).getJSONArray("cameras")
        val cameras = (0 until listedCameras.length()).map { listedCameras.getJSONObject(it) }
        assertTrue("the emulator has cameras: $cameras", cameras.isNotEmpty())
        val facings = cameras.map { it.optString("facing") }
        assertTrue("each faces a way: $facings", facings.all { it == "front" || it == "back" })

        // The camera on from the page: the plugin opens the front camera (or the first, where the
        // phone has none) and the engine sends it, which the snapshot shows as a source; the page
        // then reports a hole for its preview, mirrored, and hears the picture's shape back, while
        // the surface view behind the page draws the frames in that hole, in device pixels of the
        // page's CSS pixels.
        val opened = run("startCamera", JSONObject().put("origin", api).put("userId", user).put("device", JSONObject.NULL))
        val expectedCamera = cameras.firstOrNull { it.optString("facing") == "front" } ?: cameras.first()
        assertEquals(expectedCamera.getString("id"), opened.getString("device"))
        assertEquals(expectedCamera.getString("facing"), opened.getString("facing"))
        val sendingCamera = untilState("the camera is a source", 20) { snapshot ->
            sourcesOf(snapshot).any { it.getString("source") == "camera" && it.getBoolean("live") }
        }
        val selfSurface = sourcesOf(sendingCamera).first { it.getString("source") == "camera" }.getString("track")
        val selfTile = tile("self", selfSurface, 8, 16, 120, 160, mirrored = true, cover = true, pictureInPicture = false)
        run("setTiles", JSONObject().put("tiles", JSONArray().put(selfTile)))
        val selfShape = untilRecorded("the preview's shape reaches the page", "shapes", 15) { it.getString("surface") == selfSurface }
        assertTrue("a picture: $selfShape", selfShape.getInt("width") > 0 && selfShape.getInt("height") > 0)
        val density = context.resources.displayMetrics.density
        val expectedBounds = Rect((8 * density).roundToInt(), (16 * density).roundToInt(), (128 * density).roundToInt(), (176 * density).roundToInt())
        awaitTrue("the preview is laid out in its hole", 10) { onActivity { CallEngine.video.bounds("self") } == expectedBounds }
        awaitTrue("the preview is drawn", 15) { onActivity { CallEngine.video.renderer("self")?.firstFrameRendered } == true }
        val other = cameras.firstOrNull { it.getString("id") != opened.getString("device") }
        val cameraMoved = if (other != null) {
            val switched = run("switchCamera", JSONObject().put("origin", api).put("userId", user).put("device", other.getString("id")))
            assertEquals(other.getString("facing"), switched.getString("facing"))
            "moved to ${other.getString("id")} (${other.getString("facing")})"
        } else {
            "no other camera to move to"
        }

        // A second participant from a browser, showing video and sending Chromium's fake camera:
        // the page asks the engine to watch it, the snapshot shows the video's track, the page
        // reports a hole for it marked for the picture in picture, hears its shape, and the
        // activity enters the picture-in-picture mode on it, which the page hears as `pip`.
        val bob = JSONObject(http("POST", "$helper/second-participant")).getString("user")
        http("POST", "$helper/second-participant/show-video")
        http("POST", "$helper/second-participant/camera/start")
        run("setWatched", JSONObject().put("origin", api).put("userId", user).put("video", JSONArray().put(JSONObject().put("user", bob).put("source", "camera"))))
        val watching = untilState("the browser's camera is received", 30) { snapshot ->
            videosOf(snapshot).any { it.getString("user") == bob && it.getString("source") == "camera" }
        }
        val remoteSurface = videosOf(watching).first { it.getString("user") == bob }.getString("track")
        val remoteTile = tile("remote", remoteSurface, 0, 200, 320, 240, mirrored = false, cover = false, pictureInPicture = true)
        run("setTiles", JSONObject().put("tiles", JSONArray().put(selfTile).put(remoteTile)))
        val remoteShape = untilRecorded("the browser's camera's shape reaches the page", "shapes", 20) { it.getString("surface") == remoteSurface }
        assertTrue("a picture: $remoteShape", remoteShape.getInt("width") > 0)
        assertEquals(0, remoteShape.getInt("rotation"))
        awaitTrue("the browser's camera is drawn", 15) { onActivity { CallEngine.video.renderer("remote")?.firstFrameRendered } == true }
        val entered = onActivity { activity -> (activity.bridge.getPlugin("AspenCall").instance as AspenCallPlugin).enterPictureInPicture() }
        assertEquals("the activity enters the picture-in-picture mode", true, entered)
        untilRecorded("the page hears the picture in picture start", "pips", 15) { it.getBoolean("active") }
        assertEquals(true, onActivity { it.isInPictureInPictureMode })
        // Bringing the activity to the front again leaves the mode.
        InstrumentationRegistry.getInstrumentation().uiAutomation.executeShellCommand("am start -n ${context.packageName}/com.aspen_chat.client.MainActivity").close()
        untilRecorded("the page hears the picture in picture stop", "pips", 15) { !it.getBoolean("active") }
        awaitTrue("the browser decodes the camera", 20) { browserVideoFrames(helper) > 10 }

        // Malformed video commands are refused by name.
        assertTrue(refusal("setWatched", JSONObject().put("origin", api).put("userId", user).put("video", JSONArray().put(JSONObject().put("user", bob).put("source", "microphone")))).contains("source"))
        assertTrue(refusal("setTiles", JSONObject().put("tiles", JSONArray().put(JSONObject().put("tile", "t").put("surface", "s")))).contains("rect"))

        // The camera off from the page: the source leaves the snapshot and the capture stops.
        run("stopCamera", JSONObject().put("origin", api).put("userId", user))
        untilState("the camera leaves the sources", 15) { snapshot ->
            snapshot.getLong("revision") > sendingCamera.getLong("revision") && sourcesOf(snapshot).none { it.getString("source") == "camera" }
        }
        assertTrue(!CallEngine.camera(context).isOn)
        run("setTiles", JSONObject().put("tiles", JSONArray()))

        // A file from the page: the browser offers one, which reaches the page in the snapshot's
        // `files`; the page accepts it through the plugin into a document `FileRegistry` holds,
        // as the app's create picker would have it hold one, and the snapshot shows the transfer
        // complete, the bytes written being the bytes offered. An acceptance naming no document
        // is refused by name.
        assertTrue("the channel lets the user transfer files", connected.getJSONObject("grants").getBoolean("transferFiles"))
        val browserOffer = JSONObject(
            http("POST", "$helper/second-participant/offer", """{"name":"from-browser.bin","size":300000,"allowDirect":true}"""),
        )
        val browserOfferId = browserOffer.getString("offer")
        val offeredHash = browserOffer.getString("sha256")
        untilState("the browser's offer reaches the page", 15) { snapshot ->
            filesOf(snapshot, "offers").any { it.getString("id") == browserOfferId }
        }
        val badAccept = refusal("acceptOffer", JSONObject().put("origin", api).put("userId", user).put("offer", browserOfferId).put("mode", "directPreferred"))
        assertTrue(badAccept, badAccept.contains("destination"))
        val receivedFile = File(context.cacheDir, "received-$browserOfferId.bin")
        val destination = FileRegistry.shared().addReceived(DocumentSink.open(context.contentResolver, Uri.fromFile(receivedFile)))
        run("acceptOffer", JSONObject().put("origin", api).put("userId", user).put("offer", browserOfferId).put("mode", "directPreferred").put("destination", destination))
        val received = untilState("the browser's file arrives", 60) { snapshot ->
            filesOf(snapshot, "transfers").any { it.getString("offer") == browserOfferId && it.getString("status") == "completed" }
        }
        val receivedTransfer = filesOf(received, "transfers").single { it.getString("offer") == browserOfferId }
        assertEquals("receiver", receivedTransfer.getString("role"))
        assertEquals(300000, receivedTransfer.getInt("bytes"))
        assertEquals("direct", receivedTransfer.getString("route"))
        assertEquals("the bytes written are the bytes offered", offeredHash, sha256(receivedFile))
        assertTrue("the files' commands failed nowhere: ${received.getJSONObject("files")}", received.getJSONObject("files").isNull("failure"))

        // The share from the page: the system's media projection dialog is accepted (it is the
        // system's own window, reached through UI Automator), the capture starts, and the engine
        // sends its picture and sound as external sources on a capture connection of their own (a
        // second peer connection, from the share's factory) while the call's service runs with the
        // projection's kind; the preview is a hole like the camera's, and the browser, watching,
        // decodes the picture and receives the sound on the share's audio section of the
        // `{user}-share` stream. The emulator plays nothing for the capture to hear, so the sound
        // is silence, carried all the same.
        assertTrue("the channel lets the user share", connected.getJSONObject("grants").getBoolean("shareScreen"))
        val sharesLive = { snapshot: JSONObject ->
            val live = { name: String -> sourcesOf(snapshot).any { it.getString("source") == name && it.getBoolean("live") && it.getBoolean("external") } }
            live("screen") && live("screenAudio")
        }
        // The share is started and stopped twice: a share's factory disposed while the engine's
        // capture connection still ran from it crashed the process on a Pixel a moment after the
        // first stop (its audio encoder posting to the factory's deleted worker thread, or the
        // engine's `replaceTrack` reading the freed connection), so after each stop the factory
        // must go only once that connection has closed (`CaptureFactory`), with the call going on
        // and the browser still hearing the microphone, and the second share must start from a
        // fresh factory as the first did.
        fun share(nth: String): Triple<JSONObject, JSONObject?, Int> {
            val before = states().length()
            // This share's snapshots alone: the first share's, live and then gone, are still recorded.
            val revisionBefore = states().getJSONObject(before - 1).getLong("revision")
            val thisShareLive = { snapshot: JSONObject -> snapshot.getLong("revision") > revisionBefore && sharesLive(snapshot) }
            val shareStarted = outcomeLater("startScreenShare", JSONObject().put("origin", api).put("userId", user).put("audio", true))
            acceptProjectionDialog()
            val shareAnswer = shareStarted()
            assertTrue("the $nth consent resolved: $shareAnswer", !shareAnswer.has("error"))
            // A mirrored display composes a frame only as the screen changes, so the page keeps
            // something moving while it is shared, as a shared screen in use does.
            evaluate(MOVING_BOX)
            awaitTrue("the $nth share's sources are live", 30, diagnosis = {
                val all = states()
                val screen = CallEngine.screen(context)
                val seen = (before until all.length()).map { all.getJSONObject(it) }.joinToString(" | ") { state ->
                    "${state.getLong("revision")} ${state.getString("status")}: " +
                        sourcesOf(state).joinToString(",") { "${it.getString("source")}${if (it.getBoolean("live")) "+" else "-"}${if (it.getBoolean("external")) "x" else ""}" } +
                        (state.optJSONObject("sourceRefused")?.let { " refused ${it.getString("source")}: ${it.getJSONObject("refusal").getString("detail")}" } ?: "")
                }
                "capture active ${screen.isActive}, on ${screen.isOn}, frames captured ${screen.framesCaptured}; states $seen; " +
                    "share events ${evaluate("JSON.stringify(window.__aspenCallTest.shares)")}"
            }) { (before until states().length()).any { thisShareLive(states().getJSONObject(it)) } }
            val sharing = untilState("the $nth share's sources are live", 5, thisShareLive)
            assertTrue(CallEngine.screen(context).isOn)
            awaitTrue("the service runs with the projection's kind", 10) { serviceTypes() and ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION != 0 }
            val shareSurface = sourcesOf(sharing).first { it.getString("source") == "screen" }.getString("track")
            val shareTile = tile("share", shareSurface, 0, 420, 320, 180, mirrored = false, cover = false, pictureInPicture = false)
            run("setTiles", JSONObject().put("tiles", JSONArray().put(shareTile)))
            val shareShape = untilRecorded("the $nth share preview's shape reaches the page", "shapes", 15) { it.getString("surface") == shareSurface }
            assertTrue("a picture: $shareShape", shareShape.getInt("width") > 0 && shareShape.getInt("height") > 0)
            awaitTrue("the $nth share preview is drawn", 15) { onActivity { CallEngine.video.renderer("share")?.firstFrameRendered } == true }
            awaitTrue("the browser sees the $nth share", 30) { browserScreens(helper).contains(user) }
            var shareSample: JSONObject? = null
            awaitTrue("the browser decodes a picture of the $nth share", 30) {
                val sampled = http("GET", "$helper/second-participant/screen-sample?user=$user")
                val parsed = if (sampled == "null") null else JSONObject(sampled)
                shareSample = parsed
                parsed != null && parsed.getDouble("brightness") > 5
            }
            val audioPacketsBefore = browserShareAudioPackets(helper, user)
            var shareAudioPackets = 0
            awaitTrue("the browser receives the $nth share's sound", 30) {
                shareAudioPackets = browserShareAudioPackets(helper, user) - audioPacketsBefore
                shareAudioPackets > 20
            }
            run("stopScreenShare", JSONObject().put("origin", api).put("userId", user))
            evaluate("document.getElementById('aspen-moving')?.remove(); 'removed'")
            untilState("the $nth share leaves the sources", 15) { snapshot ->
                snapshot.getLong("revision") > sharing.getLong("revision") && sourcesOf(snapshot).none { it.getString("source").startsWith("screen") }
            }
            assertTrue(!CallEngine.screen(context).isOn)
            awaitTrue("the $nth share's factory goes once its capture connection has closed", 15) { CallEngine.screen(context).factoryDisposed }
            awaitTrue("the browser sees the $nth share go", 20) { browserScreens(helper).isEmpty() }
            awaitTrue("the service drops the projection's kind", 10) { serviceTypes() and ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION == 0 }
            run("setTiles", JSONObject().put("tiles", JSONArray()))
            // The call outlives the share: the crash came within half a second of the stop.
            val (packetsAtStop, _) = browserInbound(helper)
            Thread.sleep(3_000)
            val latest = JSONObject(run("state", JSONObject().put("origin", api).put("userId", user)).getString("state"))
            assertEquals("the call goes on after the $nth share: $latest", "connected", latest.getString("status"))
            val (packetsAfter, _) = browserInbound(helper)
            assertTrue("the browser still receives the microphone after the $nth share ($packetsAtStop → $packetsAfter packets)", packetsAfter > packetsAtStop)
            return Triple(shareShape, shareSample, shareAudioPackets)
        }
        val (shareShape, shareSample, shareAudioPackets) = share("first")
        share("second")
        // The dialog declined: the plugin rejects with `denied`, and no source is asked for.
        val declinedStarted = outcomeLater("startScreenShare", JSONObject().put("origin", api).put("userId", user).put("audio", true))
        declineProjectionDialog()
        val declined = declinedStarted()
        assertTrue("declined: $declined", declined.optString("error").contains("not allowed"))
        assertTrue(!CallEngine.screen(context).isActive)

        // Leaving: the page sees the call idle, in order, and a fresh read is the latest published.
        run("leave", JSONObject().put("origin", api).put("userId", user))
        val left = untilState("the leave reaches the page", 15) { it.getLong("revision") > connected.getLong("revision") && it.getString("status") == "idle" }
        assertTrue(left.isNull("session"))
        val all = states()
        val revisions = (statesBefore until all.length()).map { all.getJSONObject(it).getLong("revision") }
        assertEquals("snapshots arrive in revision order: $revisions", revisions.sorted(), revisions)
        assertEquals("no snapshot twice: $revisions", revisions.toSet().size, revisions.size)
        val fresh = JSONObject(run("state", JSONObject().put("origin", api).put("userId", user)).getString("state"))
        assertEquals("a fresh read is the latest published", revisions.last(), fresh.getLong("revision"))
        assertNotEquals("the renewed token is kept", "stale-session-token", store.accountWhere(CallAccount(api, user)::names)?.optString("sessionToken"))
        untilRoutes("the routes empty after the call", 15) { it.getJSONArray("routes").length() == 0 }
        println(
            "call-plugin-test: the page read the idle snapshot (receiver $hasReceiver), joined $channel through the plugin and heard " +
                "${revisions.size} snapshots in order (${revisions.first()}…${revisions.last()}): joining, connected as $user, muted, unmuted, idle; " +
                "routes $kinds, moved to $moved as the routes events said; listed $facings cameras, turned the camera on (${opened.getString("device")}, " +
                "facing ${opened.getString("facing")}), heard its preview's shape ${selfShape.getInt("width")}×${selfShape.getInt("height")} at ${selfShape.getInt("rotation")}° " +
                "for a hole laid out at $expectedBounds and drawn, $cameraMoved; watched $bob's camera (shape ${remoteShape.getInt("width")}×${remoteShape.getInt("height")}), " +
                "entered the picture in picture on it and left it, had bad video commands refused, turned the camera off; received " +
                "${receivedTransfer.getInt("bytes")} bytes of the browser's file ${receivedTransfer.getString("route")} through the page (hash matched); shared the screen " +
                "(${shareShape.getInt("width")}×${shareShape.getInt("height")}, the browser decoding it at brightness ${shareSample?.optDouble("brightness")} " +
                "and receiving $shareAudioPackets packets of its sound, silence here) with the service of the projection's kind, stopped it, its factory going " +
                "once its capture connection had closed and the call going on, shared and stopped it again, had a declined dialog rejected; a fresh read matched the latest",
        )
    }

    /**
     * How far the native picture trails the page while a hole moves, for judging by eye: the page
     * hides its own content, draws a red-bordered box, and moves it across the screen and back,
     * three passes of 200 CSS pixels in 800 ms each (about four pixels a frame), reporting the
     * box's inside as a hole every animation frame as the app's `nativeVideo.ts` does, with the
     * emulator's camera drawn in it; `scripts/check_mobile_call.py --record-trailing` records the
     * emulator's screen around it, and the recording is frame-stepped (`android-builds.md`, Video).
     * Runs only with the argument `ASPEN_CALL_TRAILING`, since it is a recording, not a check.
     */
    @Test
    fun pictureFollowsAMovingHole() {
        assumeTrue("ASPEN_CALL_TRAILING is not given", InstrumentationRegistry.getArguments().getString("ASPEN_CALL_TRAILING") == "1")
        scenario = ActivityScenario.launch(MainActivity::class.java)
        awaitTrue("the page's Capacitor is up", 60) { evaluate("typeof window.Capacitor?.registerPlugin") == "\"function\"" }
        val camera = CallEngine.camera(context)
        var surface: String? = null
        val latch = CountDownLatch(1)
        scenario!!.onActivity {
            camera.start(null, CallAccount("trailing", "trailing")) { result ->
                surface = result.getOrNull()?.first
                latch.countDown()
            }
        }
        assertTrue("the camera opens", latch.await(20, TimeUnit.SECONDS))
        val track = surface ?: throw AssertionError("no camera track")
        try {
            // `evaluateJavascript` answers the expression's value at once, so the page records when it is done.
            evaluate("window.__aspenTrailing = null; (" + TRAILING_SCRIPT.replace("SURFACE", JSONObject.quote(track)) + ").then((v) => { window.__aspenTrailing = v; }); 'started'")
            awaitTrue("the passes end", 30) { evaluate("window.__aspenTrailing") == "\"done\"" }
            println("call-plugin-test: recorded the picture following a moving hole")
        } finally {
            onActivity { camera.stop() }
        }
    }

    // --- Helpers --------------------------------------------------------------------------------

    /** Runs `script` in the page, on the main thread, and answers its result as the web view writes it (JSON). */
    private fun evaluate(script: String): String {
        val latch = CountDownLatch(1)
        var result = "null"
        scenario!!.onActivity { activity ->
            activity.bridge.webView.evaluateJavascript(script) { value ->
                result = value ?: "null"
                latch.countDown()
            }
        }
        assertTrue("the page answered", latch.await(20, TimeUnit.SECONDS))
        return result
    }

    /** What the plugin's `method` resolved with (an object, or an empty one for nothing). */
    private fun run(method: String, options: JSONObject): JSONObject {
        val outcome = outcome(method, options)
        if (outcome.has("error")) {
            fail("$method was refused: ${outcome.getString("error")}")
        }
        return outcome.optJSONObject("ok") ?: JSONObject()
    }

    /** The words the plugin refused `method` with. */
    private fun refusal(method: String, options: JSONObject): String {
        val outcome = outcome(method, options)
        if (!outcome.has("error")) {
            fail("$method was not refused: $outcome")
        }
        return outcome.getString("error")
    }

    private fun outcome(method: String, options: JSONObject): JSONObject = outcomeLater(method, options)()

    /**
     * Runs the plugin's `method` and answers a function that waits for its outcome, for a method
     * the test must answer a system dialog of before it settles.
     */
    private fun outcomeLater(method: String, options: JSONObject): () -> JSONObject {
        runs += 1
        val id = "run$runs"
        evaluate("window.__aspenCallRun(${JSONObject.quote(id)}, ${JSONObject.quote(method)}, $options)")
        return { settled(id, method) }
    }

    private fun settled(id: String, method: String): JSONObject {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(20)
        while (true) {
            val answer = evaluate("window.__aspenCallTest.results[${JSONObject.quote(id)}] ?? null")
            if (answer != "null") {
                return JSONObject(answer)
            }
            if (System.nanoTime() > deadline) {
                fail("$method did not settle within 20 s")
            }
            Thread.sleep(50)
        }
    }

    private fun states(): JSONArray = JSONArray(evaluate("window.__aspenCallTest.states"))

    /** The snapshot's `files.<list>`: its offers or its transfers. */
    private fun filesOf(snapshot: JSONObject, list: String): List<JSONObject> {
        val items = snapshot.getJSONObject("files").getJSONArray(list)
        return (0 until items.length()).map { items.getJSONObject(it) }
    }

    private fun sourcesOf(snapshot: JSONObject): List<JSONObject> {
        val sources = snapshot.optJSONArray("sources") ?: JSONArray()
        return (0 until sources.length()).map { sources.getJSONObject(it) }
    }

    private fun videosOf(snapshot: JSONObject): List<JSONObject> {
        val videos = snapshot.optJSONArray("videos") ?: JSONArray()
        return (0 until videos.length()).map { videos.getJSONObject(it) }
    }

    /** A hole as the page reports one (`TileReport`), in CSS pixels. */
    private fun tile(id: String, surface: String, x: Int, y: Int, width: Int, height: Int, mirrored: Boolean, cover: Boolean, pictureInPicture: Boolean): JSONObject =
        JSONObject()
            .put("tile", id)
            .put("surface", surface)
            .put("rect", JSONObject().put("x", x).put("y", y).put("width", width).put("height", height))
            .put("visible", true)
            .put("mirrored", mirrored)
            .put("cover", cover)
            .put("fullScreen", false)
            .put("pictureInPicture", pictureInPicture)

    /** `read` on the activity's main thread, waiting for its answer. */
    private fun <T> onActivity(read: (MainActivity) -> T): T? {
        var answer: T? = null
        val latch = CountDownLatch(1)
        scenario!!.onActivity { activity ->
            answer = read(activity)
            latch.countDown()
        }
        assertTrue("the activity answered", latch.await(10, TimeUnit.SECONDS))
        return answer
    }

    /** The first event the page recorded in `list` (`shapes`, `pips`) of which `holds`, waiting up to `seconds`. */
    private fun untilRecorded(what: String, list: String, seconds: Long, holds: (JSONObject) -> Boolean): JSONObject {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(seconds)
        while (true) {
            val all = JSONArray(evaluate("window.__aspenCallTest.$list"))
            for (i in 0 until all.length()) {
                val entry = all.getJSONObject(i)
                if (holds(entry)) {
                    return entry
                }
            }
            if (System.nanoTime() > deadline) {
                fail("$what did not happen within $seconds s: $all")
            }
            Thread.sleep(100)
        }
    }

    /**
     * Answers the system's media projection dialog, which is another app's window: the whole
     * screen where the dialog offers a choice (Android 14 and later offer one app first, its
     * button then leading to an app picker), then its start button, whichever words this version
     * gives it (Start, Share, Start now).
     */
    private fun acceptProjectionDialog() {
        val device = UiDevice.getInstance(InstrumentationRegistry.getInstrumentation())
        val dialog = device.wait(Until.findObject(By.textContains("creen")), 15_000)
        assertTrue("the media projection dialog appears: ${windowTexts(device)}", dialog != null)
        val entireScreen = By.text(Pattern.compile("(?i).*entire screen.*"))
        val oneApp = device.findObject(By.text(Pattern.compile("(?i).*(single|one) app.*")))
        if (oneApp != null && device.findObject(entireScreen) == null) {
            // The choice is a spinner reading the one-app option; opening it lists the screen.
            oneApp.click()
            val option = device.wait(Until.findObject(entireScreen), 5_000)
            assertTrue("the dialog offers the whole screen: ${windowTexts(device)}", option != null)
            option!!.click()
            device.wait(Until.hasObject(By.text(Pattern.compile("(?i)^(?!.*(single|one) app).*"))), 2_000)
        }
        val startButton = By.clazz(Pattern.compile(".*Button")).text(Pattern.compile("(?i)^(start|share)(?! one app).*"))
        val start = device.wait(Until.findObject(startButton), 10_000)
        assertTrue("the dialog has a start button: ${windowTexts(device)}", start != null)
        start!!.click()
        device.wait(Until.gone(startButton), 10_000)
    }

    /** Declines the system's media projection dialog. */
    private fun declineProjectionDialog() {
        val device = UiDevice.getInstance(InstrumentationRegistry.getInstrumentation())
        val cancel = device.wait(Until.findObject(By.clickable(true).text(Pattern.compile("(?i)cancel.*"))), 15_000)
        assertTrue("the media projection dialog has a cancel button: ${windowTexts(device)}", cancel != null)
        cancel!!.click()
    }

    /** Every node of the screen's windows with text, as `class: text`, for a dialog that is not as expected. */
    private fun windowTexts(device: UiDevice): String {
        val out = java.io.ByteArrayOutputStream()
        device.dumpWindowHierarchy(out)
        return Regex("""<node[^>]*>""").findAll(out.toString()).mapNotNull { node ->
            val attributes = node.value
            val text = Regex("""\btext="([^"]*)"""").find(attributes)?.groupValues?.get(1) ?: ""
            if (text.isEmpty()) {
                null
            } else {
                val clazz = Regex("""\bclass="([^"]*)"""").find(attributes)?.groupValues?.get(1) ?: "?"
                val clickable = Regex("""\bclickable="([^"]*)"""").find(attributes)?.groupValues?.get(1) ?: "?"
                "$clazz${if (clickable == "true") "(clickable)" else ""}: $text"
            }
        }.joinToString("; ")
    }

    /** The foreground service types the call's service runs with now, or 0 without one. */
    private fun serviceTypes(): Int = CallService.types

    /** Whose screens the browser's page shows, from the helper's report. */
    private fun browserScreens(helper: String): List<String> {
        val screens = JSONObject(http("GET", "$helper/second-participant/report")).getJSONArray("screens")
        return (0 until screens.length()).map { screens.getString(it) }
    }

    /**
     * How many packets of `user`'s share's sound the browser has received: those of the inbound
     * audio stream whose section is in the stream `{user}-share`.
     */
    private fun browserShareAudioPackets(helper: String, user: String): Int {
        val report = JSONObject(http("GET", "$helper/second-participant/report"))
        val sections = report.getJSONArray("sections")
        val mids = (0 until sections.length()).map { sections.getJSONObject(it) }
            .filter { it.optString("stream") == "$user-share" && it.optString("kind") == "audio" }
            .map { it.optString("mid") }
            .toSet()
        val streams = report.getJSONArray("streams")
        var packets = 0
        for (i in 0 until streams.length()) {
            val stream = streams.getJSONObject(i)
            if (stream.optString("direction") == "inbound" && stream.optString("kind") == "audio" && mids.contains(stream.optString("mid"))) {
                packets += stream.optInt("packets")
            }
        }
        return packets
    }

    private fun latestRoutes(): JSONObject? {
        val answer = evaluate("window.__aspenCallTest.routes.at(-1) ?? null")
        return if (answer == "null") null else JSONObject(answer)
    }

    private fun kindsOf(routes: JSONObject): List<String> {
        val listed = routes.getJSONArray("routes")
        return (0 until listed.length()).map { listed.getJSONObject(it).getString("kind") }
    }

    /** The kind of the route in use, or `null` when none is. */
    private fun current(routes: JSONObject): String? {
        val listed = routes.getJSONArray("routes")
        return (0 until listed.length()).map { listed.getJSONObject(it) }.firstOrNull { it.getBoolean("inUse") }?.getString("kind")
    }

    /** The first snapshot the page recorded of which `holds`, waiting for it up to `seconds`. */
    private fun untilState(what: String, seconds: Long, holds: (JSONObject) -> Boolean): JSONObject {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(seconds)
        while (true) {
            val all = states()
            for (i in 0 until all.length()) {
                val snapshot = all.getJSONObject(i)
                if (holds(snapshot)) {
                    return snapshot
                }
            }
            if (System.nanoTime() > deadline) {
                fail("$what did not happen within $seconds s: $all")
            }
            Thread.sleep(100)
        }
    }

    /** The latest routes the page recorded once `holds` of them, waiting up to `seconds`. */
    private fun untilRoutes(what: String, seconds: Long, holds: (JSONObject) -> Boolean): JSONObject {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(seconds)
        while (true) {
            val latest = latestRoutes()
            if (latest != null && holds(latest)) {
                return latest
            }
            if (System.nanoTime() > deadline) {
                fail("$what did not happen within $seconds s: $latest")
            }
            Thread.sleep(100)
        }
    }

    /**
     * Waits for `holds`, up to `seconds`; past them the failure says `what`, with `diagnosis`
     * of what was seen.
     */
    private fun awaitTrue(what: String, seconds: Long, diagnosis: (() -> String)? = null, holds: () -> Boolean) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(seconds)
        while (!holds()) {
            if (System.nanoTime() > deadline) {
                fail("$what did not happen within $seconds s" + (diagnosis?.let { ": ${it()}" } ?: ""))
            }
            Thread.sleep(200)
        }
    }

    private companion object {
        /** The page's side of `pictureFollowsAMovingHole`; `SURFACE` is replaced by the camera's track. */
        val TRAILING_SCRIPT = """

    (async () => {
      const plugin = window.Capacitor.registerPlugin("AspenCall");
      const root = document.getElementById("root");
      if (root) root.style.display = "none";
      for (const node of [document.documentElement, document.body]) node.style.background = "transparent";
      const box = document.createElement("div");
      box.id = "aspen-trailing";
      Object.assign(box.style, { position: "fixed", top: "300px", left: "20px", width: "160px", height: "120px", boxSizing: "border-box", border: "2px solid #ff0000", zIndex: "99999", pointerEvents: "none" });
      document.body.append(box);
      const report = () => {
        const r = box.getBoundingClientRect();
        void plugin.setTiles({ tiles: [{ tile: "trailing", surface: SURFACE, rect: { x: r.left + 2, y: r.top + 2, width: r.width - 4, height: r.height - 4 }, visible: true, mirrored: false, cover: true, fullScreen: false, pictureInPicture: false }] });
      };
      report();
      await new Promise((resolve) => setTimeout(resolve, 1500));
      // Three passes across 200 px, each 800 ms, about four pixels a frame at sixty frames a second.
      const start = performance.now();
      const passes = 3, pass = 800;
      await new Promise((resolve) => {
        const step = (now) => {
          const t = Math.min(passes, (now - start) / pass);
          const within = t - Math.floor(t);
          const forward = Math.floor(t) % 2 === 0;
          box.style.left = `${'$'}{20 + 200 * (forward ? within : 1 - within)}px`;
          report();
          if (t < passes) requestAnimationFrame(step); else resolve();
        };
        requestAnimationFrame(step);
      });
      await new Promise((resolve) => setTimeout(resolve, 500));
      box.remove();
      if (root) root.style.display = "";
      for (const node of [document.documentElement, document.body]) node.style.background = "";
      await plugin.setTiles({ tiles: [] });
      return "done";
    })()
        """.trimIndent()

        /** A box the page keeps moving while the screen is shared, so the mirrored display has frames to compose. */
        val MOVING_BOX = """
            (() => {
              const box = document.createElement("div");
              box.id = "aspen-moving";
              Object.assign(box.style, { position: "fixed", top: "200px", left: "0px", width: "200px", height: "200px", background: "#ffffff", zIndex: "99999", pointerEvents: "none" });
              document.body.append(box);
              const start = performance.now();
              const step = (now) => {
                if (!box.isConnected) return;
                box.style.left = `${'$'}{((now - start) / 8) % 300}px`;
                requestAnimationFrame(step);
              };
              requestAnimationFrame(step);
              return "moving";
            })()
        """.trimIndent()

        /**
         * What the page records under `window.__aspenCallTest`: the plugin's events, each `state`
         * one read as the engine's JSON with its origin beside, and each command's outcome by name.
         */
        val RECORDER = """
            (() => {
              const plugin = window.Capacitor.registerPlugin("AspenCall");
              const record = { states: [], routes: [], shapes: [], pips: [], shares: [], results: {} };
              window.__aspenCallTest = record;
              plugin.addListener("state", (published) => record.states.push({ ...JSON.parse(published.state), origin: published.origin, userId: published.userId }));
              plugin.addListener("routes", (routes) => record.routes.push(routes));
              plugin.addListener("shape", (shape) => record.shapes.push(shape));
              plugin.addListener("pip", (pip) => record.pips.push(pip));
              plugin.addListener("share", (share) => record.shares.push(share));
              window.__aspenCallRun = (id, method, options) => {
                void plugin[method](options).then(
                  (value) => { record.results[id] = { ok: value === undefined ? null : value }; },
                  (error) => { record.results[id] = { error: String(error && error.message || error) }; },
                );
              };
              return "ready";
            })()
        """.trimIndent()
    }
}
