package dev.pico.etenhance;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.UUID;

/** Only sandbox file IPC: no process execution, root request or network access. */
final class PanelChannel {
    static final String LANE_TUNING = "tuning";
    static final String LANE_CAMERA = "camera";
    static final String LANE_MODULE = "module";

    private final File directory;
    private final String lane;

    PanelChannel(File directory) {
        this(directory, inferLane(directory));
    }

    PanelChannel(File directory, String lane) {
        this.directory = directory;
        this.lane = lane;
        directory.mkdirs();
    }

    private static String inferLane(File directory) {
        String name = directory.getName();
        if (LANE_CAMERA.equals(name)) return LANE_CAMERA;
        if (LANE_MODULE.equals(name)) return LANE_MODULE;
        return LANE_TUNING;
    }

    static boolean actionAllowedForLane(String lane, String action) {
        if (LANE_TUNING.equals(lane)) {
            switch (action) {
                case "read": case "defaults": case "balanced": case "responsive": case "raw":
                case "check": case "write": case "apply":
                    return true;
                default:
                    return false;
            }
        }
        if (LANE_CAMERA.equals(lane)) {
            switch (action) {
                case "camera-status": case "camera-on": case "camera-off":
                case "camera-results-on": case "camera-results-off":
                case "camera-eyes-on": case "camera-eyes-off":
                    return true;
                default:
                    return false;
            }
        }
        if (LANE_MODULE.equals(lane)) {
            return "module-status".equals(action) || "module-apply".equals(action);
        }
        return false;
    }

    static String encode(String id, String action, String configuration) throws IOException {
        switch (action) {
            case "read": case "defaults": case "balanced": case "responsive": case "raw": case "apply":
            case "camera-status": case "camera-on": case "camera-off":
            case "camera-results-on": case "camera-results-off":
            case "camera-eyes-on": case "camera-eyes-off":
            case "module-status": configuration = ""; break;
            case "write": case "check": case "module-apply": break;
            default: throw new IOException("Unknown action");
        }
        if (configuration.getBytes(StandardCharsets.UTF_8).length > 16384 || configuration.indexOf('\0') >= 0)
            throw new IOException("Configuration exceeds the protocol limits");
        if (!id.matches("[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}"))
            throw new IOException("Invalid request identifier");
        return "PPC1\n" + id + "\n" + action + "\n" + configuration;
    }

    static String encodeForLane(String lane, String id, String action, String configuration) throws IOException {
        if (!actionAllowedForLane(lane, action)) throw new IOException("Action not allowed for lane");
        return encode(id, action, configuration);
    }

    String submit(String action, String configuration) throws IOException {
        final String id = UUID.randomUUID().toString();
        File next = new File(directory, "request.new");
        Files.write(next.toPath(), encodeForLane(lane, id, action, configuration).getBytes(StandardCharsets.UTF_8));
        Files.move(next.toPath(), new File(directory, "request.txt").toPath(),
            StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING);
        return id;
    }

    boolean requestQueued() { return new File(directory, "request.txt").isFile(); }

    /** Remove request.txt only if it still holds this exact unpicked request id. */
    boolean cancelQueued(String id) {
        if (id == null || id.isEmpty()) return false;
        File file = new File(directory, "request.txt");
        if (!file.isFile()) return false;
        try {
            String text = new String(Files.readAllBytes(file.toPath()), StandardCharsets.UTF_8);
            if (!text.startsWith("PPC1\n" + id + "\n")) return false;
            return Files.deleteIfExists(file.toPath());
        } catch (IOException ignored) {
            return false;
        }
    }

    String[] response(String id) throws IOException {
        File file = new File(directory, "reply.txt");
        if (!file.isFile()) return null;
        String[] parts = new String(Files.readAllBytes(file.toPath()), StandardCharsets.UTF_8).split("\n", 4);
        if (parts.length != 4 || !parts[0].equals("PPR1") || !parts[1].equals(id)) return null;
        return new String[]{parts[2], parts[3]};
    }
}
