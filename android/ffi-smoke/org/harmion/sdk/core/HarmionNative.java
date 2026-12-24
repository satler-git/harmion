package org.harmion.sdk.core;

/**
 * JNI declarations mirrored by the Kotlin {@code HarmionNative} object in the
 * SDK module. Used by the host JVM smoke tests.
 */
public class HarmionNative {
    static {
        System.loadLibrary("harmion_sdk_native");
    }

    public native String connect(String connection, String credential);

    public native String anonymous(String connection);

    public native String close(long handle);

    public native String callRaw(long handle, String operation, String bodyHex);

    public native String encodeSaveRequest(String request);

    public native String encodeQueryRequest(String condition, int limit);

    public native String encodeQueryNextRequest(String cursor, int limit);

    public native String save(long handle, String request);

    public native String get(long handle, String content);

    public native String query(long handle, String condition, int limit);

    public native String subscribe(long handle, String condition);

    public native String subscriptionNext(long handle, long subscription);

    public native String unsubscribe(long handle, long subscription);

    public native String connectStart(long handle, String offer);

    public native String connectStatus(long handle, String request);

    public native String connectComplete(long handle, String request);

    public native String tokenExchange(String connection, String clientId, String code);

    public native String tokenRefresh(String connection, String clientId, String refreshToken);

    public native String randomHex(int count);
}
