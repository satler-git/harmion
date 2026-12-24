import java.io.File;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Host-side owner management smoke test: initial owner enrollment is authorized
 * by the in-process node channel, R2 owner-enforce requires a signature over
 * the node challenge, and a replayed challenge is rejected.
 */
public final class OwnerSmoke {
    private static final String SEED =
            "0909090909090909090909090909090909090909090909090909090909090909";

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    private static String unescape(String value) {
        StringBuilder builder = new StringBuilder();
        for (int i = 0; i < value.length(); i++) {
            char c = value.charAt(i);
            if (c != '\\') {
                builder.append(c);
                continue;
            }
            char next = value.charAt(++i);
            switch (next) {
                case 'n' -> builder.append('\n');
                case 'r' -> builder.append('\r');
                case 't' -> builder.append('\t');
                case '"' -> builder.append('"');
                case '\\' -> builder.append('\\');
                case '/' -> builder.append('/');
                case 'u' -> {
                    builder.append((char) Integer.parseInt(value.substring(i + 1, i + 5), 16));
                    i += 4;
                }
                default -> builder.append(next);
            }
        }
        return builder.toString();
    }

    private static String field(String json, String name) {
        Matcher matcher =
                Pattern.compile("\"" + name + "\"\\s*:\\s*\"((?:[^\"\\\\]|\\\\.)*)\"").matcher(json);
        require(matcher.find(), "missing " + name + " in " + json);
        return unescape(matcher.group(1));
    }

    private static String hex(String text) {
        StringBuilder builder = new StringBuilder();
        for (byte value : text.getBytes(StandardCharsets.UTF_8)) {
            builder.append(String.format("%02x", value));
        }
        return builder.toString();
    }

    private static String hexBytes(byte[] bytes) {
        StringBuilder builder = new StringBuilder();
        for (byte value : bytes) {
            builder.append(String.format("%02x", value));
        }
        return builder.toString();
    }

    public static void main(String[] args) throws Exception {
        File root = new File(args[0]);
        root.getParentFile().mkdirs();
        String path = root.getAbsolutePath();
        String options =
                "{\"use_iroh\":false,\"public_lookup\":false,\"sync_seconds\":0,"
                        + "\"worker_threads\":1}";
        org.harmion.android.core.HarmionNative node =
                new org.harmion.android.core.HarmionNative();
        String initialized = node.initialize(path, options);
        require(initialized.contains("\"ok\":true"), initialized);
        String started = node.start(path, options);
        require(started.contains("\"ok\":true"), started);
        Matcher handleMatcher = Pattern.compile("\"handle\"\\s*:\\s*(\\d+)").matcher(started);
        require(handleMatcher.find(), started);
        long handle = Long.parseLong(handleMatcher.group(1));
        try {
            String key = node.ownerPublicKey(SEED);
            String publicKey = field(key, "public_key");
            require(publicKey.startsWith("ssh-ed25519 "), publicKey);
            String enrolled = node.ownerEnroll(handle, publicKey, "primary");
            require(enrolled.contains("\"ok\":true"), enrolled);
            require(enrolled.contains("\"enrolled\":true"), enrolled);
            require(field(enrolled, "recovery_code").length() == 64, enrolled);

            String body = "{\"enforce\":true}";
            String bodyHex = hex(body);
            String challengeBody =
                    "{\"operation\":\"owner-enforce\",\"args_sha256\":\""
                            + hexBytes(MessageDigest.getInstance("SHA-256")
                                    .digest(body.getBytes(StandardCharsets.UTF_8)))
                            + "\"}";
            String challengeReply =
                    node.manage(handle, "owner-challenge", hex(challengeBody), "", "");
            require(challengeReply.contains("\"ok\":true"), challengeReply);
            String challenge = field(challengeReply, "challenge");
            String statement = field(challengeReply, "statement");
            String signed = node.ownerSign(SEED, statement);
            require(signed.contains("\"ok\":true"), signed);
            String signature = field(signed, "signature");
            require(signature.startsWith("-----BEGIN SSH SIGNATURE-----"), signature);

            String enforced = node.manage(handle, "owner-enforce", bodyHex, challenge, signature);
            require(enforced.contains("\"ok\":true"), enforced);
            require(enforced.contains("\"enforce\":true"), enforced);
            // A replayed challenge must be rejected.
            String replay = node.manage(handle, "owner-enforce", bodyHex, challenge, signature);
            require(!replay.contains("\"ok\":true"), replay);
        } finally {
            String stopped = node.stop(handle);
            require(stopped.contains("\"stopped\":true"), stopped);
        }
        System.out.println("owner management smoke test: OK");
    }
}
