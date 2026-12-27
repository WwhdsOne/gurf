package valuepolicy

func sizes() {
	a := make([]byte, 2)
	_ = a[0]
	_ = a[2]
	_ = a[:3]
	b := []int{1, 2}
	_ = b[2]
	_ = b[1:3]
	c := make([]int, 1, 4)
	_ = c[2]
	_ = c[:3]
	_ = c[:5]
	var d []string
	_ = d[0]
	e := make([]byte, 2)
	e = append(e, 1)
	_ = e[2]
}
func byIndex(a []int, n int) int { return a[n] }

func view() int {
	a := make([]int, 1, 3)
	b := a[:2]
	var c []int = []int{7}
	return b[1] + c[0]
}
func fixed() int {
	var c []int = []int{7}
	return c[2]
}
func unknown(input []int) int {
	var r []int = input
	return r[1]
}
func fromGroup(n int64) int8 {
	x, y := int64(1), n
	_ = x
	return int8(y)
}
