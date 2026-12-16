package dev.composter.bridge;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;

import com.google.common.base.Preconditions;
import org.bukkit.inventory.meta.BookMeta;

/**
 * The meta of a {@code writable_book} or {@code written_book} (CraftBukkit's {@code CraftMetaBook}): title, author,
 * generation and pages are fields and become the {@code writable_book_content} / {@code written_book_content}
 * component (as the core stores them: plain string pages) when the item is sent to the core. {@link #written} says which
 * of the two the item is; it follows the material the meta was made for and {@code PlayerEditBookEvent#setSigning}.
 */
final class McsBookMeta extends McsItemMeta implements BookMeta {
    static final String WRITABLE = "minecraft:writable_book_content";
    static final String WRITTEN = "minecraft:written_book_content";
    private static final int MAX_PAGE_LENGTH = 1024;
    private static final int MAX_PAGES = 100;
    private static final int MAX_TITLE_LENGTH = 32;

    boolean written;
    private String title;
    private String author;
    private Generation generation;
    private List<String> pages = new ArrayList<>();

    McsBookMeta(boolean written) {
        this.written = written;
    }

    private McsBookMeta(McsBookMeta o) {
        super(o);
        written = o.written;
        title = o.title;
        author = o.author;
        generation = o.generation;
        pages = new ArrayList<>(o.pages);
    }

    static boolean isBook(org.bukkit.Material m) {
        return m == org.bukkit.Material.WRITABLE_BOOK || m == org.bukkit.Material.WRITTEN_BOOK;
    }

    // ---- the core's components ----

    @Override
    void loadComponents(String hex) {
        super.loadComponents(hex);
        pages = new ArrayList<>();
        title = null;
        author = null;
        generation = null;
        Object content = components.remove(written ? WRITTEN : WRITABLE);
        components.remove(written ? WRITABLE : WRITTEN);
        if (!(content instanceof Map<?, ?> map)) return;
        if (map.get("pages") instanceof List<?> list) {
            for (Object page : list) {
                if (page instanceof String s) pages.add(s);
                else if (page instanceof Map<?, ?> m && m.get("raw") instanceof String raw) pages.add(raw);
            }
        }
        if (written) {
            if (map.get("title") instanceof String s) title = s;
            else if (map.get("title") instanceof Map<?, ?> m && m.get("raw") instanceof String raw) title = raw;
            if (map.get("author") instanceof String s) author = s;
            if (map.get("generation") instanceof Number n) {
                generation = switch (n.intValue()) {
                    case 1 -> Generation.COPY_OF_ORIGINAL;
                    case 2 -> Generation.COPY_OF_COPY;
                    case 3 -> Generation.TATTERED;
                    default -> Generation.ORIGINAL;
                };
            }
        }
    }

    @Override
    Map<String, Object> preserved() {
        Map<String, Object> all = super.preserved();
        Map<String, Object> content = new LinkedHashMap<>();
        if (written) {
            if (title == null && author == null && generation == null && pages.isEmpty()) return all;
            content.put("title", title == null ? "" : title);
            content.put("author", author == null ? "" : author);
            content.put("generation", generation == null ? 0 : generation.ordinal());
            content.put("pages", new ArrayList<Object>(pages));
            all.put(WRITTEN, content);
        } else if (!pages.isEmpty()) {
            content.put("pages", new ArrayList<Object>(pages));
            all.put(WRITABLE, content);
        }
        return all;
    }

    @Override
    boolean isEmpty() {
        return super.isEmpty() && pages.isEmpty() && title == null && author == null && generation == null;
    }

    // ---- BookMeta ----

    @Override public boolean hasTitle() { return title != null; }
    @Override public String getTitle() { return title; }

    @Override
    public boolean setTitle(String title) {
        if (title == null) {
            this.title = null;
            return true;
        }
        if (title.length() > MAX_TITLE_LENGTH) return false;
        this.title = title;
        return true;
    }

    @Override public boolean hasAuthor() { return author != null; }
    @Override public String getAuthor() { return author; }
    @Override public void setAuthor(String author) { this.author = author; }
    @Override public boolean hasGeneration() { return generation != null; }
    @Override public Generation getGeneration() { return generation; }
    @Override public void setGeneration(Generation generation) { this.generation = generation; }
    @Override public boolean hasPages() { return !pages.isEmpty(); }

    @Override
    public String getPage(int page) {
        Objects.checkIndex(page - 1, pages.size());
        return pages.get(page - 1);
    }

    private static String limited(String text) {
        String s = text == null ? "" : text;
        return s.length() > MAX_PAGE_LENGTH ? s.substring(0, MAX_PAGE_LENGTH) : s;
    }

    @Override
    public void setPage(int page, String text) {
        if (page < 1 || page > pages.size()) throw new IllegalArgumentException("Invalid page number " + page + "/" + pages.size());
        pages.set(page - 1, limited(text));
    }

    @Override public List<String> getPages() { return List.copyOf(pages); }

    @Override
    public void setPages(List<String> pages) {
        this.pages = new ArrayList<>();
        for (String page : pages) addPage(page);
    }

    @Override public void setPages(String... pages) { setPages(List.of(pages)); }

    @Override
    public void addPage(String... pages) {
        for (String page : pages) {
            if (this.pages.size() >= MAX_PAGES) return;
            this.pages.add(limited(page));
        }
    }

    @Override public int getPageCount() { return pages.size(); }

    @Override
    public BookMeta.Spigot spigot() {
        return new BookMeta.Spigot() {
            private net.md_5.bungee.api.chat.BaseComponent[] component(String page) {
                return new net.md_5.bungee.api.chat.BaseComponent[] {net.md_5.bungee.api.chat.TextComponent.fromLegacy(page)};
            }

            private String legacy(net.md_5.bungee.api.chat.BaseComponent[] page) {
                return net.md_5.bungee.api.chat.BaseComponent.toLegacyText(page);
            }

            @Override
            public net.md_5.bungee.api.chat.BaseComponent[] getPage(int page) {
                Preconditions.checkArgument(page > 0 && page <= pages.size(), "Invalid page number");
                return component(pages.get(page - 1));
            }

            @Override
            public void setPage(int page, net.md_5.bungee.api.chat.BaseComponent... text) {
                Preconditions.checkArgument(page > 0 && page <= pages.size(), "Invalid page number");
                pages.set(page - 1, legacy(text));
            }

            @Override
            public List<net.md_5.bungee.api.chat.BaseComponent[]> getPages() {
                List<net.md_5.bungee.api.chat.BaseComponent[]> out = new ArrayList<>();
                for (String p : pages) out.add(component(p));
                return java.util.Collections.unmodifiableList(out);
            }

            @Override
            public void setPages(List<net.md_5.bungee.api.chat.BaseComponent[]> list) {
                pages.clear();
                for (net.md_5.bungee.api.chat.BaseComponent[] p : list) pages.add(legacy(p));
            }

            @Override
            public void setPages(net.md_5.bungee.api.chat.BaseComponent[]... list) {
                setPages(java.util.Arrays.asList(list));
            }

            @Override
            public void addPage(net.md_5.bungee.api.chat.BaseComponent[]... list) {
                for (net.md_5.bungee.api.chat.BaseComponent[] p : list) pages.add(legacy(p));
            }
        };
    }

    // ---- object ----

    @Override
    public McsBookMeta clone() {
        return new McsBookMeta(this);
    }

    @Override
    public boolean equals(Object o) {
        return o instanceof McsBookMeta m && super.equals(o) && written == m.written && Objects.equals(title, m.title)
                && Objects.equals(author, m.author) && generation == m.generation && pages.equals(m.pages);
    }

    @Override
    public int hashCode() {
        return Objects.hash(super.hashCode(), written, title, author, generation, pages);
    }
}
