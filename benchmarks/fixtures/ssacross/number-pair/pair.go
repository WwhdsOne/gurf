package numbers

var total int

func Pair(x, y int) (int, int) { return x, y + 1 }

func Add(x int) int {
	total += x
	return total
}
