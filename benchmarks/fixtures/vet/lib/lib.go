package lib

const New = 7

//go:fix inline
const Old = New

type Current int

//go:fix inline
type Previous = Current

//go:fix inline
func Inc(i int) int { return i + 1 }
