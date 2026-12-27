package sample

import (
	"encoding/json"
	"example.org/expanded/helper"
	"fmt"
)

type Request struct {
	UserID string `json:"user_id"`
	Order  int
}

//print a request
func Print(v Request) {

	buf, err := json.Marshal(v)

	if err != nil {
		return
	}
	fmt.Println(helper.Label, buf)

}
