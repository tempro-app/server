// What the panel says, in Spanish.

import type { Text } from './index';

export const es: Text = {
  product: 'tempro',
  loading: 'Cargando…',
  retry: 'Volver a intentarlo',
  unreachable: 'El panel no está disponible',
  email: {
    title: 'Iniciar sesión',
    label: 'Correo electrónico',
    hint: 'Te enviaremos un código para iniciar sesión. No hay contraseñas.',
    send: 'Enviar código',
    sending: 'Enviando…',
    missing: 'Escribe tu correo electrónico.',
  },
  code: {
    title: 'Escribe el código',
    label: 'Código de 6 cifras',
    sent: 'Si {email} pertenece a un miembro, el código está en camino.',
    hint: 'Dura 10 minutos y solo funciona en esta pestaña: no la cierres mientras consultas el correo.',
    sign_in: 'Iniciar sesión',
    signing_in: 'Iniciando sesión…',
    send: 'Enviar otro código',
    sending: 'Enviando…',
    resent: 'Has pedido otro código. Solo funciona el más reciente.',
    change: 'Cambiar el correo',
    incomplete: 'Escribe las 6 cifras del código.',
  },
  notes: {
    ended: 'Tu sesión ha terminado. Vuelve a iniciar sesión.',
    signed_out: 'Has cerrado la sesión.',
    signed_out_everywhere: 'Has cerrado la sesión en todos los dispositivos.',
    everywhere_not_done:
      'Tu sesión ya había terminado, así que no se ha cerrado en tus otros dispositivos. Para hacerlo, inicia sesión y vuelve a intentarlo.',
    everywhere_unsure:
      'La sesión está cerrada aquí, pero no hemos podido confirmarlo en tus otros dispositivos. Para asegurarte, inicia sesión y vuelve a intentarlo.',
  },
  notices: {
    changed: 'Este navegador tiene ahora la sesión de {email}.',
    left_alone: 'Este navegador tiene ahora la sesión de {email}. No hemos cerrado esa sesión.',
  },
  roles: { owner: 'Titular', admin: 'Administración', professional: 'Profesional' },
  choose: {
    title: 'Elige un negocio',
    switch: 'Cambiar de negocio',
  },
  home: {
    empty:
      'Has iniciado sesión. Las páginas para gestionar el negocio todavía no están disponibles.',
  },
  none: {
    title: 'No tienes ningún negocio aquí',
    why: '{email} no pertenece ahora a ningún negocio. Pide a su titular que te añada, o cierra la sesión y usa otro correo.',
  },
  missing: {
    title: 'No podemos abrir esta página',
    why: 'La dirección no es correcta o es de un negocio al que no perteneces.',
    back: 'Volver a tu negocio',
    back_many: 'Volver a tus negocios',
  },
  out: {
    here: 'Cerrar sesión',
    leaving: 'Cerrando sesión…',
    everywhere: 'Cerrar sesión en todos los dispositivos',
    question: '¿Cerrar la sesión en todos los dispositivos?',
    consequence:
      'Se cerrará en este dispositivo y en todos los demás. Necesitarás otro código para volver a entrar.',
    cancel: 'Cancelar',
  },
  unsure: {
    code: 'El servidor no lo ha confirmado. Puede que se haya enviado un código, pero no funcionará aquí. Revisa la conexión y pide otro.',
    sign_in:
      'No hemos podido confirmar el inicio de sesión. Vuelve a probar el código o pide otro.',
    sign_out: 'No hemos podido confirmar que la sesión se ha cerrado. Vuelve a intentarlo.',
  },
  soon: 'en un momento',
  after: 'dentro de {time}',
  errors: {
    too_many_codes: 'Se han pedido demasiados códigos para este correo. Pide otro {when}.',
    rate_limited: 'Demasiadas peticiones desde tu conexión. Vuelve a intentarlo {when}.',
    invalid_sign_in_code:
      'Ese código no funciona. Revísalo o pide otro: duran 10 minutos y solo funciona el más reciente.',
    invalid_email: 'Revisa el correo electrónico.',
    sign_in_unavailable:
      'Este servidor no puede enviar correos, así que nadie puede iniciar sesión. Contacta con quien lo administra.',
    temporarily_unavailable: 'El servidor está ocupado. Vuelve a intentarlo en un momento.',
    outcome_unknown: 'No sabemos si se ha hecho. Vuelve a intentarlo.',
    cross_site_request:
      'El servidor no ha aceptado esta página. Abre el panel en su dirección habitual y vuelve a intentarlo.',
    not_signed_in: 'No has iniciado sesión.',
    internal_error: 'Algo ha fallado. Vuelve a intentarlo.',
    network: 'No hay conexión con el servidor. Revísala y vuelve a intentarlo.',
  },
};
