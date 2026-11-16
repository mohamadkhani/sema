package demo;

import java.util.List;

/** Example fixture for the codec M0 slice. */
public class Foo {
    private int count;
    private String name, label;

    public Foo(int count) {
        this.count = count;
    }

    public int total(List<Integer> items) {
        int sum = 0;
        for (var x : items) {
            sum += x;
        }
        return sum;
    }

    public int total(List<Integer> items, int offset) {
        return total(items) + offset;
    }

    static class Inner {
        void touch() {
            count++;
        }
    }
}
