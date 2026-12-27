package valuepolicy

import "math"

type Count int64
type ID uint16
type Code = int8
type Pair struct{ Count Count }

func pack(n int, id uint64, m int32, c Count, p Pair) {
	_ = uint8(n)
	_ = uint16(id)
	_ = int64(id)
	_ = uint(m)
	_ = uint64(m)
	_ = ID(c)
	_ = Code(p.Count)
	_ = int8(int32(c))
	_ = int32(uint8(1))
	_ = int32(n) // #nosec G115
	_ = uint(n)
	_ = int64(m)
	_ = uint8(id & 255)
}
func guard(x int64) uint8 {
	if x < 0 || x > 255 {
		return 0
	}
	return uint8(x)
}
func within(x int64) int8 {
	if x >= math.MinInt8 && x <= math.MaxInt8 {
		return int8(x)
	}
	return 0
}
func partial(x int64) uint8 {
	if x > 255 {
		return 0
	}
	return uint8(x)
}
func safe(id uint64) uint16 {
	if id > math.MaxUint16 {
		return 0
	}
	return uint16(id)
}
func assignments(x uint64) uint16 {
	value := x
	return uint16(value)
}
func width(x int64, u uint64) {
	_ = byte(x)
	_ = rune(x)
	_ = int(u)
	_ = int32(x + 1)
	_ = int32(int64(10))
}
func length(data []byte) {
	_ = uint(len(data))
	_ = uint8(len(data))
}
