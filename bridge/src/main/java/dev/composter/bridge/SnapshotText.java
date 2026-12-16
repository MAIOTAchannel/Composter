package dev.composter.bridge;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * The flat, finite SNBT subset emitted by McsEntitySnapshot.getAsString.
 * EntityFactory permits rejection of unsupported formats. Do not search a
 * nested tag for an id or silently turn an unsupported template into a mob.
 */
final class SnapshotText {
    private final String text;
    private int cursor;

    private SnapshotText(String text) { this.text = text; }

    static Map<String, Object> read(String text) {
        if (text == null || text.length() > 65536) throw new IllegalArgumentException("Invalid snapshot input");
        return new SnapshotText(text).readRoot();
    }

    private Map<String, Object> readRoot() {
        var fields = new LinkedHashMap<String, Object>();
        expect('{');
        do {
            String key = word();
            expect(':');
            Object value = switch (key) {
                case "id", "CustomName" -> quoted();
                case "Rotation" -> numbers(2);
                case "Pos", "Motion" -> numbers(3);
                case "Health" -> number();
                case "Age", "Fire" -> integer();
                case "AgeLocked", "CustomNameVisible", "Glowing", "Silent", "NoGravity",
                        "Invulnerable", "NoAI", "PersistenceRequired" -> flag();
                default -> throw invalid();
            };
            if (fields.put(key, value) != null) throw invalid();
        } while (take(','));
        expect('}');
        skip();
        if (cursor != text.length() || !fields.containsKey("id")) throw invalid();
        return fields;
    }

    private void skip() {
        while (cursor < text.length() && Character.isWhitespace(text.charAt(cursor))) cursor++;
    }

    private boolean take(char expected) {
        skip();
        if (cursor == text.length() || text.charAt(cursor) != expected) return false;
        cursor++;
        return true;
    }

    private void expect(char expected) {
        if (!take(expected)) throw invalid();
    }

    private String quoted() {
        skip();
        if (cursor == text.length()) throw invalid();
        char quote = text.charAt(cursor++);
        if (quote != '"' && quote != '\'') throw invalid();
        StringBuilder value = new StringBuilder();
        while (cursor < text.length()) {
            char c = text.charAt(cursor++);
            if (c == quote) return value.toString();
            if (c == '\\') {
                if (cursor == text.length()) throw invalid();
                c = text.charAt(cursor++);
                if (c != '\\' && c != quote) throw invalid();
            }
            value.append(c);
        }
        throw invalid();
    }

    private String word() {
        skip();
        int start = cursor;
        while (cursor < text.length()) {
            char c = text.charAt(cursor);
            if (Character.isWhitespace(c) || ":,]}".indexOf(c) >= 0) break;
            cursor++;
        }
        if (cursor == start) throw invalid();
        return text.substring(start, cursor);
    }

    private int integer() {
        String token = word();
        if (token.endsWith("s") || token.endsWith("S")) token = token.substring(0, token.length() - 1);
        return Integer.parseInt(token);
    }

    private byte flag() {
        return switch (word()) {
            case "1b", "1B", "true" -> 1;
            case "0b", "0B", "false" -> 0;
            default -> throw invalid();
        };
    }

    private double number() {
        double value = Double.parseDouble(word());
        if (!Double.isFinite(value)) throw invalid();
        return value;
    }

    private List<Double> numbers(int count) {
        var values = new ArrayList<Double>(count);
        expect('[');
        for (int i = 0; i < count; i++) {
            if (i != 0) expect(',');
            values.add(number());
        }
        expect(']');
        return values;
    }

    private IllegalArgumentException invalid() {
        return new IllegalArgumentException("Invalid or unsupported snapshot at " + cursor);
    }
}
