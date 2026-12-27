package example
import (
 "github.com/gin-gonic/gin"
 "github.com/gofiber/fiber/v2"
)
type User struct { Name string `validate:"dive" gorm:"size:bad"` }
func register(r *gin.Engine, app *fiber.App) {
    r.GET("/foo", nil)
    r.GET("/foo", nil)
    app.Use("/foo")
    n:=0
    n+=1
    n=n
}
