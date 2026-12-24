/**
 * Host-side node process: runs the node cdylib in its own JVM so the SDK smoke
 * test can talk to it from a second JVM. On Android this separation is the norm:
 * the node app and each client app are different processes.
 */
public final class NodeHost {
    public static void main(String[] args) throws Exception {
        if (args.length != 2) {
            System.err.println("usage: NodeHost <node-directory> <stop-file>");
            System.exit(2);
        }
        java.io.File root = new java.io.File(args[0]);
        root.getParentFile().mkdirs();
        String options =
                "{\"use_iroh\":false,\"public_lookup\":false,\"sync_seconds\":0,"
                        + "\"worker_threads\":1}";
        org.harmion.android.core.HarmionNative node =
                new org.harmion.android.core.HarmionNative();
        System.out.flush();
        String initialized = node.initialize(root.getAbsolutePath(), options);
        if (!initialized.contains("\"ok\":true")) {
            System.err.println("initialize failed: " + initialized);
            System.exit(1);
        }
        String started = node.start(root.getAbsolutePath(), options);
        if (!started.contains("\"ok\":true")) {
            System.err.println("start failed: " + started);
            System.exit(1);
        }
        java.util.regex.Matcher matcher =
                java.util.regex.Pattern.compile("\"handle\"\\s*:\\s*(\\d+)").matcher(started);
        if (!matcher.find()) {
            System.err.println("no handle: " + started);
            System.exit(1);
        }
        long handle = Long.parseLong(matcher.group(1));
        // Issue an ordinary app credential through the management plane so the
        // SDK smoke test exercises the normal credential flow.
        String issueBody =
                "{\"grants\":{\"read\":{\"type\":\"all\"},\"write\":{\"type\":\"all\"},"
                        + "\"call\":true,\"provide\":true},"
                        + "\"expires_at\":\"9999999999999999\"}";
        String issued =
                node.manage(
                        handle,
                        "issue-app",
                        hex(issueBody.getBytes(java.nio.charset.StandardCharsets.UTF_8)),
                        "",
                        "");
        java.util.regex.Matcher credential =
                java.util.regex.Pattern.compile("\"credential\"\\s*:\\s*\"([0-9a-f]+)\"")
                        .matcher(issued);
        if (!issued.contains("\"ok\":true") || !credential.find()) {
            System.err.println("issue-app failed: " + issued);
            System.exit(1);
        }
        java.nio.file.Files.writeString(
                new java.io.File(root, "sdk-credential").toPath(), credential.group(1));
        System.out.println("NODE READY");
        System.out.flush();

        java.io.File stop = new java.io.File(args[1]);
        while (!stop.exists()) {
            Thread.sleep(200);
        }
        String stopped = node.stop(handle);
        System.out.println("NODE STOPPED " + stopped);
    }

    private static String hex(byte[] bytes) {
        StringBuilder builder = new StringBuilder(bytes.length * 2);
        for (byte value : bytes) {
            builder.append(String.format("%02x", value));
        }
        return builder.toString();
    }
}
