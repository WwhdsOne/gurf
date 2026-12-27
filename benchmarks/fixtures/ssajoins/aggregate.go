package ssajoins

type Item struct {
	Count int
	Size  int
}

func next() (Item, error)  { return Item{}, nil }
func build() Item          { return Item{Count: read()} }
func ptr() *Item           { return &Item{Count: read()} }
func pair() (*Item, error) { return ptr(), nil }
func field(v Item) Item    { v = build(); v.Count = 1; return v }
func bare(v Item) Item     { v = build(); return v }
func consume(v Item) int   { v = build(); return v.Count }
func indirect(v *Item) int { v = ptr(); return v.Count }
func fieldPair() error {
	item, err := next()
	println(item.Count)
	item, err = next()
	return err
}
func pointerPair() error {
	item, err := pair()
	println(item.Count)
	item, err = pair()
	return err
}
func last() {
	v := build()
	println(v.Count)
	v = build()
}

func Replaced(list []any, choose bool) int {
	var previous *Item
	for _, entry := range list {
		if current, ok := entry.(*Item); ok {
			previous = current
		}
	}
	if choose {
		previous = ptr()
	} else {
		previous = ptr()
	}
	return previous.Count
}
