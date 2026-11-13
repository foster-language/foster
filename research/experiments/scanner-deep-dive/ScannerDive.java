import io.github.parseworks.taker.*;
import io.github.parseworks.taker.parsers.Chars;
import java.lang.management.ManagementFactory;
import java.util.function.IntToLongFunction;

public class ScannerDive {
    static volatile long sink;
    static final CharPredicate LOWER = c -> c >= 'a' && c <= 'z';
    static long fullText(Taker<String> parser, String text, int n) {
        long sum = 0;
        for (int i = 0; i < n; i++) sum += parser.parseAll(text).value().length();
        return sum;
    }
    static long prefixText(Taker<String> parser, String text, int n) {
        long sum = 0;
        for (int i = 0; i < n; i++) sum += parser.parse(text).value().length();
        return sum;
    }
    static long reuseInput(Taker<String> parser, Input input, int n) {
        long sum = 0;
        for (int i = 0; i < n; i++) sum += parser.parse(input).value().length();
        return sum;
    }
    static long fullCount(Taker<Integer> parser, String text, int n) {
        long sum = 0;
        for (int i = 0; i < n; i++) sum += parser.parseAll(text).value();
        return sum;
    }
    static int callbackScan(String text, CharPredicate predicate) {
        int end = 0;
        while (end < text.length() && predicate.test(text.charAt(end))) end++;
        return end;
    }
    static int inlineScan(String text) {
        int end = 0;
        while (end < text.length()) {
            int c = text.charAt(end);
            if (c < 'a' || c > 'z') break;
            end++;
        }
        return end;
    }
    static long kernel(String text, int n, boolean callback) {
        long sum = 0;
        for (int i = 0; i < n; i++) sum += callback ? callbackScan(text, LOWER) : inlineScan(text);
        return sum;
    }
    static void measure(String name, int expected, IntToLongFunction workload, boolean allocation) {
        long warmUntil = System.nanoTime() + 750_000_000L;
        do { sink = workload.applyAsLong(1024); } while (System.nanoTime() < warmUntil);
        if (allocation) {
            var bean = (com.sun.management.ThreadMXBean) ManagementFactory.getThreadMXBean();
            int n = 10000;
            long before = bean.getThreadAllocatedBytes(Thread.currentThread().threadId());
            long sum = workload.applyAsLong(n);
            long bytes = bean.getThreadAllocatedBytes(Thread.currentThread().threadId()) - before;
            if (sum != (long) expected * n) throw new AssertionError(name);
            sink = sum;
            System.out.println("ALLOC," + name + "," + n + "," + bytes);
            return;
        }
        int n = 1;
        while (true) {
            long start = System.nanoTime();
            long sum = workload.applyAsLong(n);
            long elapsed = System.nanoTime() - start;
            if (sum != (long) expected * n) throw new AssertionError(name);
            sink = sum;
            if (elapsed >= 50_000_000L) break;
            n = Math.multiplyExact(n, 2);
        }
        for (int i = 0; i < 5; i++) {
            long start = System.nanoTime();
            long sum = workload.applyAsLong(n);
            long elapsed = System.nanoTime() - start;
            if (sum != (long) expected * n) throw new AssertionError(name);
            sink = sum;
            System.out.println(name + "," + n + "," + elapsed + "," + sum);
        }
    }
    public static void main(String[] args) {
        boolean allocation = args.length > 0 && args[0].equals("--alloc");
        var parser = Chars.takeWhile(LOWER);
        var count = Chars.countWhile(LOWER);
        for (int length : new int[]{1, 16, 256, 4096}) {
            var text = "abcdefghijklmnopqrstuvwxyz".repeat((length + 25) / 26).substring(0, length);
            var partial = text + "!";
            var input = Input.of(text);
            if (parser.parseAll(text).value() != text) throw new AssertionError("whole-string sharing");
            if (parser.parse(partial).value() == partial) throw new AssertionError("prefix range");
            measure("full_text_" + length, length, n -> fullText(parser, text, n), allocation);
            measure("full_count_" + length, length, n -> fullCount(count, text, n), allocation);
            measure("prefix_text_" + length, length, n -> prefixText(parser, partial, n), allocation);
            measure("reuse_input_" + length, length, n -> reuseInput(parser, input, n), allocation);
            measure("callback_loop_" + length, length, n -> kernel(text, n, true), allocation);
            measure("inline_range_" + length, length, n -> kernel(text, n, false), allocation);
        }
    }
}
