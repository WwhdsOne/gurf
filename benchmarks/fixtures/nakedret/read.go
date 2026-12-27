package values

func Read(raw int) (n int, ok bool) {
	if raw < 0 {
		return
	}
	n = raw
	ok = true
	return
}

func Boundary(raw int) (n int) {
	n = raw
	return
}

func Explicit(raw int) (n int) {
	if raw < 0 {
		return 0
	}
	return raw
}
