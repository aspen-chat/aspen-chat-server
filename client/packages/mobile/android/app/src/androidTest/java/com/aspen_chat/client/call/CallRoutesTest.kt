package com.aspen_chat.client.call

import android.os.ParcelUuid
import android.telecom.DisconnectCause
import androidx.core.telecom.CallControlResult
import androidx.core.telecom.CallControlScope
import androidx.core.telecom.CallEndpointCompat
import androidx.core.telecom.CallException
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.aspen_chat.client.call.CallTestSupport.awaitTrue
import java.util.UUID
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * `CallRoutes` against a call whose Telecom never lists its endpoints, as Android 14's Telecom
 * leaves a call it told them to before handing its control over: the device's endpoints are the
 * routes, a choice made before any was listed is asked of Telecom once they are, the current route
 * is the one Telecom confirmed a move to and not one it refused, until Telecom names one itself;
 * and once Telecom lists the call's own they stand for the rest of the call, the device's
 * forgotten. Telecom here is a stand-in control scope, so the order of what it tells is the
 * test's to choose; the call engine's tests show the same against the system's Telecom.
 */
@RunWith(AndroidJUnit4::class)
class CallRoutesTest {
    private val earpiece = CallEndpointCompat("Earpiece", CallEndpointCompat.TYPE_EARPIECE, ParcelUuid(UUID.randomUUID()))
    private val speaker = CallEndpointCompat("Speaker", CallEndpointCompat.TYPE_SPEAKER, ParcelUuid(UUID.randomUUID()))
    private val headset = CallEndpointCompat("Headset", CallEndpointCompat.TYPE_WIRED_HEADSET, ParcelUuid(UUID.randomUUID()))

    /** Telecom's side of one call: says nothing until the test makes it, and answers moves with `answer`. */
    private class SilentTelecom : CallControlScope {
        val available = MutableSharedFlow<List<CallEndpointCompat>>(replay = 1)
        val current = MutableSharedFlow<CallEndpointCompat>(replay = 1)
        val requested = CopyOnWriteArrayList<CallEndpointCompat>()
        @Volatile var answer: CallControlResult = CallControlResult.Success()

        override val coroutineContext: CoroutineContext = Dispatchers.Default
        override fun getCallId(): ParcelUuid = ParcelUuid(UUID(0, 1))
        override suspend fun setActive(): CallControlResult = CallControlResult.Success()
        override suspend fun setInactive(): CallControlResult = CallControlResult.Success()
        override suspend fun answer(callType: Int): CallControlResult = CallControlResult.Success()
        override suspend fun disconnect(disconnectCause: DisconnectCause): CallControlResult = CallControlResult.Success()
        override suspend fun requestEndpointChange(endpoint: CallEndpointCompat): CallControlResult {
            requested.add(endpoint)
            return answer
        }
        override val currentCallEndpoint: Flow<CallEndpointCompat> = current
        override val availableEndpoints: Flow<List<CallEndpointCompat>> = available
        override val isMuted: Flow<Boolean> = MutableStateFlow(false)
    }

    private fun kinds(routes: CallRoutes) = routes.routes.map { it.kind }

    @Test
    fun theDevicesRoutesStandInUntilTelecomListsItsOwn() = runBlocking {
        val routes = CallRoutes(InstrumentationRegistry.getInstrumentation().targetContext)
        val telecom = SilentTelecom()
        val device = MutableStateFlow<List<CallEndpointCompat>>(emptyList())

        // Chosen before anything is listed, as the app chooses as a call starts: kept.
        assertTrue(routes.select(CallRoutes.Kind.SPEAKER))
        assertEquals(CallRoutes.Kind.SPEAKER, routes.chosen)
        routes.attach(telecom, device)
        delay(300)
        assertTrue("nothing is listed, so nothing is asked: ${telecom.requested}", telecom.requested.isEmpty())
        assertTrue(routes.routes.isEmpty())

        // The device's endpoints arrive while Telecom says nothing: they are the routes, the choice
        // is asked of Telecom, and its confirmation makes the loudspeaker current.
        device.value = listOf(earpiece, speaker)
        awaitTrue("the device's endpoints are the routes", 5) { kinds(routes).toSet() == setOf(CallRoutes.Kind.EARPIECE, CallRoutes.Kind.SPEAKER) }
        awaitTrue("the confirmed move makes the loudspeaker current", 5) { routes.currentKind == CallRoutes.Kind.SPEAKER }
        assertEquals(listOf(speaker), telecom.requested.toList())
        assertEquals(CallRoutes.Kind.SPEAKER, routes.routes.single { it.current }.kind)

        // A move Telecom refuses changes nothing; one it confirms moves the call.
        telecom.answer = CallControlResult.Error(CallException.ERROR_UNKNOWN)
        assertTrue(routes.select(CallRoutes.Kind.EARPIECE))
        awaitTrue("the refused move is asked", 5) { telecom.requested.size == 2 }
        delay(300)
        assertEquals(CallRoutes.Kind.SPEAKER, routes.currentKind)
        telecom.answer = CallControlResult.Success()
        assertTrue(routes.select(CallRoutes.Kind.EARPIECE))
        awaitTrue("the confirmed move makes the earpiece current", 5) { routes.currentKind == CallRoutes.Kind.EARPIECE }
        assertFalse("no kind the routes lack", routes.select(CallRoutes.Kind.BLUETOOTH))

        // Once Telecom names the current endpoint, a confirmation no longer moves it: Telecom's word
        // on where the call plays stands.
        telecom.current.emit(speaker)
        awaitTrue("Telecom's current endpoint stands", 5) { routes.currentKind == CallRoutes.Kind.SPEAKER }
        assertTrue(routes.select(CallRoutes.Kind.EARPIECE))
        awaitTrue("the move is asked", 5) { telecom.requested.size == 4 }
        delay(300)
        assertEquals(CallRoutes.Kind.SPEAKER, routes.currentKind)

        // Telecom's own list replaces the device's for the rest of the call.
        telecom.available.emit(listOf(headset, speaker))
        awaitTrue("Telecom's endpoints are the routes", 5) { kinds(routes) == listOf(CallRoutes.Kind.WIRED_HEADSET, CallRoutes.Kind.SPEAKER) }
        device.value = listOf(earpiece)
        delay(300)
        assertEquals(listOf(CallRoutes.Kind.WIRED_HEADSET, CallRoutes.Kind.SPEAKER), kinds(routes))

        routes.detach()
        awaitTrue("the call's end empties the routes", 5) { routes.routes.isEmpty() }
        assertNull(routes.chosen)
        assertNull(routes.currentKind)
        println("call-routes-test: the device's routes stood in while Telecom was silent; asked ${telecom.requested.map { CallRoutes.Kind.of(it) }}")
    }
}
