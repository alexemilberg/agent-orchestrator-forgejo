package forgejo

import (
	"strconv"
	"testing"
	"time"
)

func TestTTLCacheExpiresAndStaysBounded(t *testing.T) {
	clock := &fakeClock{t: time.Date(2026, 11, 22, 12, 0, 0, 0, time.UTC)}
	c := newTTLCache[int](time.Minute, clock.now)
	c.set("a", 1)
	if v, ok := c.get("a"); !ok || v != 1 {
		t.Fatalf("get = %d, %v", v, ok)
	}
	clock.advance(time.Minute)
	if _, ok := c.get("a"); ok {
		t.Fatal("entry must expire after its TTL")
	}
	for i := 0; i < cacheMaxItems; i++ {
		c.set(strconv.Itoa(i), i)
	}
	c.set("over", 1) // full of live entries: the cache resets instead of growing
	if len(c.entries) > cacheMaxItems {
		t.Fatalf("cache grew to %d entries", len(c.entries))
	}
	if v, ok := c.get("over"); !ok || v != 1 {
		t.Fatal("the newest entry must be kept")
	}
}
