package com.aspen_chat.client.age;

import static org.junit.Assert.assertEquals;

import org.junit.Test;

public class AspenAgePluginTest {

    @Test
    public void aBandStartingBelowEighteenIsAMinor() {
        assertEquals("minor", AspenAgePlugin.signal(0));
        assertEquals("minor", AspenAgePlugin.signal(13));
        assertEquals("minor", AspenAgePlugin.signal(16));
        assertEquals("minor", AspenAgePlugin.signal(17));
    }

    @Test
    public void aBandStartingAtEighteenOrAboveIsAnAdult() {
        assertEquals("adult", AspenAgePlugin.signal(18));
        assertEquals("adult", AspenAgePlugin.signal(21));
    }

    @Test
    public void noBandIsNoSignal() {
        assertEquals("none", AspenAgePlugin.signal(null));
    }
}
