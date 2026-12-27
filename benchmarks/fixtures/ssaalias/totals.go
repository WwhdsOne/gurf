package ssaalias

type Invoice struct {
	Base int
	Tax  int
}

func amount() int { return 50 }

func Replaced() int {
	total := amount()
	p := &total
	q := p
	*q = amount()
	return *p
}

func Adjusted(total int) int {
	p := &total
	*p = amount()
	return total
}

func Recalculated() int {
	total := amount()
	ref := &total
	total = amount()
	return *ref
}

func Conditional(discount bool) int {
	total := amount()
	ref := &total
	if discount {
		*ref = amount()
	}
	return total
}

func Selected(discount bool) int {
	total := amount()
	ref := &total
	if discount {
		*ref = amount()
	} else {
		total = amount()
	}
	return *ref
}

func Allocated() int {
	ref := new(int)
	*ref = amount()
	alias := ref
	*alias = amount()
	return *ref
}

func Fields() int {
	row := new(Invoice)
	row.Base = amount()
	row.Tax = amount()
	alias := row
	alias.Base = amount()
	return row.Base + row.Tax
}

func HandedOff(adjust func(*int)) int {
	total := amount()
	p := &total
	adjust(p)
	total = amount()
	return *p
}

func Copied() int {
	total := amount()
	p := &total
	tmp := *p
	tmp = amount()
	return tmp
}
