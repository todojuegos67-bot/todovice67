-- TodoVice 67: trucos del menu F1. El lanzador escribe ordenes en orden.txt (una por linea):
--   invencible=1|0, vehiculo=<nombre de la lista de ViceMenu>
local ORDEN = "orden.txt"
local invencible = false
local ultimo = 0

local function aplicarInvencible()
  local me = vh.native("PLAYER::PLAYER_PED_ID")
  if me == nil or me == 0 then return end
  vh.native("ENTITY::SET_ENTITY_INVINCIBLE", me, invencible)
  vh.native("ENTITY::SET_ENTITY_CAN_BE_DAMAGED", me, not invencible)
end

local function vehiculo(nombre)
  local key, kind = vh.find_model(nombre)
  if key == nil or kind ~= "vehicle" then return vh.notify("TodoVice: no existe el vehiculo " .. nombre) end
  local me = vh.native("PLAYER::PLAYER_PED_ID")
  local at = vh.native("ENTITY::GET_ENTITY_COORDS", me, true)
  local f = vh.native("ENTITY::GET_ENTITY_FORWARD_VECTOR", me)
  local h = vh.native("ENTITY::GET_ENTITY_HEADING", me)
  local v = vh.spawn_vehicle(key, {x = at.x + f.x * 5, y = at.y + f.y * 5, z = at.z + 0.5}, h)
  if v == nil then return vh.notify("TodoVice: el juego no dejo crear " .. nombre) end
  vh.notify("TodoVice: " .. nombre .. " delante")
end

local function orden(linea)
  vh.log("TodoVice orden: " .. linea)
  local k, v = linea:match("^%s*([%w_]+)%s*=%s*(.-)%s*$")
  if k == "invencible" then
    invencible = (v == "1")
    aplicarInvencible()
    vh.notify(invencible and "TodoVice: invencible" or "TodoVice: invencible quitado")
  elseif k == "vehiculo" and v ~= "" then
    vehiculo(v)
  end
end

vh.on_frame(function()
  local t = vh.ticks()
  if t - ultimo < 200 then return end
  ultimo = t
  if invencible then aplicarInvencible() end
  local texto = vh.read_file(ORDEN)
  if texto == nil or texto == "" then return end
  vh.write_file(ORDEN, "")
  for linea in texto:gmatch("[^\r\n]+") do orden(linea) end
end)
vh.log("TodoVice 67: trucos del F1 listos")
