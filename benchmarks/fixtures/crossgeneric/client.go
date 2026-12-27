package client

import (
	"net/http"

	"example.org/crossgeneric/adapter"
	"example.org/crossgeneric/store"
)

func Check(jobs *adapter.Jobs, good adapter.Healthy, fault error) {
	jobs.Read()
	jobs.LastError.Read()
	good.Read()
	if err := jobs.Read(); err != nil {
		return
	}
	inferred := store.New(fault)
	inferred.Read()
	count := store.New[uint](3)
	count.Read()
	var pair store.Pair[string, error]
	key, _ := pair.Both()
	println(key)
	var alias store.Cell[adapter.Fault]
	alias.Read()
}

func Count(cell store.Cell[adapter.Units], ids []uint, distinct store.Cell[adapter.Serial]) uint {
	n := uint(cell.Value)
	m := uint(cell.Read())
	z := uint(store.Fetch(cell))
	first := uint(store.First(ids))
	return n + m + z + first + uint(distinct.Read())
}

func Leaked(stream adapter.Replies) int {
	resp := stream.Read()
	return resp.StatusCode
}

func Closed(stream store.Reader[*http.Response]) int {
	resp := stream.Read()
	defer resp.Body.Close()
	return resp.StatusCode
}
