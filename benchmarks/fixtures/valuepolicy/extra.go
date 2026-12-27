package valuepolicy

import (
	z "compress/zlib"
	"io"
	"math"
	"strconv"
)

func named(a int64, raw string) {
	const offset int64 = 12
	_ = int16(offset)
	var value int64 = 12
	_ = uint8(value)
	small := int64(123)
	_ = int16(small)
	small = a
	_ = int8(small)
	x, _ := strconv.ParseUint(raw, 10, 8)
	_ = uint8(x)
	_ = uint16(a & 0xffff)
	if a < math.MinInt16 {
		return
	}
	if a > math.MaxInt16 {
		return
	}
	_ = int16(a)
}
func more(data []int, index int) {
	other := make([]int, 3)
	_ = other[1]
	_ = other[3] // #nosec G602
	_ = other[2:3]
	_ = other[3:]
	_ = other[4:]
	_ = other[index]
	other = data
	_ = other[9]
	v := []int{1, 2, 3}
	{
		v := make([]int, 8)
		_ = v[4]
	}
	_ = v[4]
}
func decode(in io.Reader) {
	r, _ := z.NewReaderDict(in, nil)
	io.Copy(io.Discard, r)
	io.CopyN(io.Discard, r, 16)
}
