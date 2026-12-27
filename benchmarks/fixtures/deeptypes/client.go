package client

import (
	"net/http"

	"example.org/deeptypes/history"
	"example.org/deeptypes/views"
)

func Validate(log views.Archive[error], cursor views.Current[error], safe views.Healthy) {
	history.Latest(log, "validate")
	cursor.Read()
	cursor.Previous.Previous.Read()
	safe.Read()
	if err := history.Latest(log.Previous, "validate"); err != nil {
		return
	}
	history.Problem()
}

func Recover(root *history.Node[*history.Node[error]]) {
	history.Resume(root)
}

func Count(log views.Archive[uint], old views.Archive[views.Serial], cursor views.Current[uint]) uint {
	a := uint(history.Latest(log, "size"))
	b := uint(history.Latest(log.Previous, "size"))
	c := uint(cursor.Read())
	return a + b + c + uint(history.Latest(old, "size"))
}

func Status(log views.Archive[*http.Response]) int {
	reply := history.Latest(log, "reply")
	return reply.StatusCode
}

func Closed(log views.Archive[*http.Response]) int {
	reply := history.Latest(log, "reply")
	defer reply.Body.Close()
	return reply.StatusCode
}
