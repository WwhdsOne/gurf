package parts

func split(n int) (int, int, int, int) {
	return n / 1000, n / 100 % 10, n / 10 % 10, n % 10
}

func LastDigit(n int) int {
	_, _, _, d := split(n)
	return d
}

type Digits [2]int

func (d *Digits) Fill(n int) {
	d[0], _, _, d[1] = split(n)
}

func FirstThree(n int) int {
	a, b, c, _ := split(n)
	return a + b + c
}

func Nested(n int) int {
	var first, _, _, _ = split(n)
	if n < 0 {
		first, _, _, _ = split(-n)
	}
	extract := func(n int) int {
		_, _, _, d := split(n)
		return d
	}
	return first + extract(n)
}

func Legacy(n int) {
	_, _, _, _ = split(n) //nolint:dogsled
}
