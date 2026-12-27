package ssajoins

func read() int { return 23 }
func Both(flag bool) int {
	v := read()
	if flag {
		v = read()
	} else {
		v = read()
	}
	return v
}
func One(flag bool) int {
	v := read()
	if flag {
		v = read()
	}
	return v
}
func SelectCase(n int) int {
	v := read()
	switch n {
	case 0:
		v = read()
	case 1:
		return 0
	default:
		v = read()
	}
	return v
}
func Loop(count int) int {
	v := read()
	for i := 0; i < count; i++ {
		v = read()
	}
	return v
}
func Early(flag bool) int {
	v := read()
	if flag {
		return 0
	}
	v = read()
	return v
}
func Shadow(flag bool) int {
	v := read()
	if flag {
		v := read()
		return v
	}
	v = read()
	return v
}
func Carry(flag bool) int {
	v := read()
	for flag {
		if v > 0 {
			break
		}
		v = read()
	}
	return v
}
func Nested(a, b bool) int {
	v := read()
	if a {
		if b {
			return 0
		}
		v = read()
	} else {
		v = read()
	}
	return v
}
func Named(v int, ok bool) int {
	if ok {
		v = read()
	} else {
		v = read()
	}
	return v
}
func Pair(flag bool) int {
	a, b := read(), read()
	if flag {
		a = read()
	} else {
		a = read()
	}
	return a + b
}
