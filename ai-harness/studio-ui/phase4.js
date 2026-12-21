/* Native program video and camera controls. Offline mode never invents devices. */
const cameraPanel=document.createElement('section');
cameraPanel.className='camera-panel';cameraPanel.id='cameraPanel';cameraPanel.setAttribute('aria-label','Cameras and DroidCam');
cameraPanel.innerHTML=`<h3>Cameras &amp; DroidCam</h3><span class="camera-badge" id="cameraBadge" role="status">Offline · no live camera session</span>
<div id="cameraList"><p>Open LogicCut Studio to discover connected cameras.</p></div>
<form id="cameraConnectForm"><div class="camera-inline"><div><label for="cameraWifiIp">Wi-Fi IP</label><input id="cameraWifiIp" value="192.168.50.138" readonly title="Imported read-only from Leaks_and_Logic.json"></div><div><label for="cameraWifiPort">Port</label><input id="cameraWifiPort" type="number" min="1" max="65535" value="4747" required></div></div>
<label for="cameraMode">Connection</label><select id="cameraMode"><option value="wifi">Wi-Fi</option><option value="usb">USB</option></select>
<div id="cameraUsbWrap" hidden><label for="cameraUsbDevice">USB phone</label><select id="cameraUsbDevice"><option value="">Refresh devices to discover USB phones</option></select></div>
<div class="camera-buttons"><button type="button" class="quiet-button" id="refreshCameras">Refresh Devices</button><button class="quiet-button" id="activateDroidcam">Connect / Activate DroidCam</button></div></form><p id="cameraNote" role="status">The phone must have DroidCam OBS open.</p>`;
document.querySelector('#deck .panel-scroll').prepend(cameraPanel);
let cameraInventory=null,previewUrl=null,previewMode='mjpeg',previewPending=0,latestPreview={};
let previewOpened=0,lastPreviewFrame=0,previewFailed=false,previewClosed=false;
function setText(id,text){const e=$(id);if(e.textContent!==text)e.textContent=text;}
function tickLivePreview(){
 const image=$('livePreviewImg');
 if(previewClosed||document.hidden||!previewUrl||!latestPreview.obs_live)return;
 const now=performance.now(),fresh=latestPreview.has_non_black_frame&&((latestPreview.frame_age_ms??0)<4000);
 // A decoded multipart stream keeps its URL through transient frame gaps.
 if(fresh&&image.naturalWidth>0)lastPreviewFrame=now;
 const stalled=now-(lastPreviewFrame||previewOpened)>4000;
 // Fallback only after a genuine decoder failure or four seconds with no decoded frame.
 if(previewMode==='mjpeg'&&stalled&&(previewFailed||image.naturalWidth===0))previewMode='jpeg';
 if(previewMode==='jpeg'&&fresh&&(!previewPending||now-previewPending>1500)){
  previewPending=now;image.src=previewUrl.replace('/preview.mjpg','/frame.jpg')+'?t='+Date.now();
 }
 image.hidden=!(image.naturalWidth>0&&(!stalled||fresh));
 $('monitorStatus').hidden=!image.hidden;
}

function openCameras(){setPanel('left',true);cameraPanel.scrollIntoView({block:'start'});$('cameraMode').focus()}
async function cameraAction(action){
 if(!nativeInvoke){$('cameraNote').textContent='Open the desktop app to connect a real camera.';openCameras();return;}
 return enqueueAction(async()=>{try{const result=await action();renderCameraInventory(result);await refreshNative();$('cameraNote').textContent='Camera selection updated. Waiting for a live frame.'}catch(error){$('cameraNote').textContent=String(error);throw error}});
}
function renderCameraInventory(data){
 cameraInventory=data;const cameras=data.connected_cameras||[];
 const inventoryKey=JSON.stringify([cameras,data.droidcam_devices]);
 if(cameraPanel.dataset.inventory!==inventoryKey){cameraPanel.dataset.inventory=inventoryKey;
 $('cameraList').replaceChildren(...cameras.map(camera=>{const b=document.createElement('button');b.type='button';b.className='camera-row';b.textContent=camera.name;b.setAttribute('aria-pressed',String(data.active_camera?.device_id===camera.device_id));b.onclick=()=>cameraAction(()=>nativeInvoke('studio_select_camera',{deviceId:camera.device_id,name:camera.name}));return b}));
 if(!cameras.length){const p=document.createElement('p');p.textContent='No cameras detected. Refresh devices to try again.';$('cameraList').append(p)}
 const prior=$('cameraUsbDevice').value;
 $('cameraUsbDevice').replaceChildren(...(data.droidcam_devices||[]).filter(d=>d.device_id!=='dev_id_wifi').map(d=>{const o=document.createElement('option');o.value=d.device_id;o.textContent=d.name;return o}));
 if([...$('cameraUsbDevice').options].some(o=>o.value===prior))$('cameraUsbDevice').value=prior;
 }
 const defaults=data.camera_defaults?.droidcam;if(defaults){$('cameraWifiIp').value=defaults.wifi_ip||'192.168.50.138';if(document.activeElement!==$('cameraWifiPort'))$('cameraWifiPort').value=defaults.app_port||4747;}
 updateCameraStatus(data);
}
function updateCameraStatus(data){
 const active=data.active_camera,name=active?.name||'No camera selected';
 setText('cameraBadge',[data.obs_live?(data.camera_status||'Waiting for phone'):'Offline',data.obs_live?name:null].filter(Boolean).join(' · '));
}
function applyLivePreview(data){
 latestPreview=data;
 const image=$('livePreviewImg');
 if(data.obs_live&&typeof data.preview_url==='string'&&/^http:\/\/127\.0\.0\.1:\d+\/preview\.mjpg$/.test(data.preview_url)){
  if(!document.hidden&&(previewUrl!==data.preview_url||!image.getAttribute('src'))){previewUrl=data.preview_url;previewMode='mjpeg';previewPending=0;previewOpened=performance.now();lastPreviewFrame=0;previewFailed=false;image.crossOrigin='anonymous';image.src=previewUrl;}
  tickLivePreview();
 }else{image.hidden=true;if(previewUrl){image.removeAttribute('src');previewUrl=null;previewPending=0;}}
 $('monitorStatus').hidden=!image.hidden;
 const ip=data.camera_defaults?.droidcam?.wifi_ip||'192.168.50.138',port=data.camera_defaults?.droidcam?.app_port||4747;
 const active=data.active_camera;
 $('monitorStatusText').textContent=active&&active.kind!=='droidcam_obs'&&!data.has_non_black_frame?`Waiting for ${active.name}`:(data.obs_live?(data.camera_status||(data.droidcam_reachable?`Connecting to DroidCam at ${ip}:${port}...`:`Waiting for DroidCam app on iPhone (${ip}:${port} not reachable yet)`)):`Waiting for DroidCam (${ip}:${port})`);
 $('monitorHint').textContent=data.camera_status_subtitle||(data.obs_live?(active?.kind==='dshow_input'?'Camera is not delivering video. It may be in use by another application.':'Open DroidCam OBS on iPhone or select a camera'):'Offline preview · open LogicCut Studio for live cameras');
 updateCameraStatus(data);
 if(cameraInventory&&active){document.querySelectorAll('#cameraList .camera-row').forEach((b,i)=>b.setAttribute('aria-pressed',String(cameraInventory.connected_cameras?.[i]?.device_id===active.device_id)))}
}
$('livePreviewImg').onload=()=>{previewPending=0;if(!document.hidden&&latestPreview.has_non_black_frame){lastPreviewFrame=performance.now();$('livePreviewImg').hidden=false;$('monitorStatus').hidden=true}};
$('livePreviewImg').onerror=()=>{previewPending=0;previewFailed=true;tickLivePreview()};
document.addEventListener('visibilitychange',()=>{
 if(document.hidden){$('livePreviewImg').removeAttribute('src');previewPending=0;}
 else if(!previewClosed)applyLivePreview(latestPreview);
});
window.addEventListener('pagehide',()=>{previewClosed=true;$('livePreviewImg').removeAttribute('src');previewUrl=null;previewPending=0;window.removeEventListener('resize',syncMaximized)},{once:true});
async function loadCameraInventory(){if(nativeInvoke&&state.runtime?.obs_live)renderCameraInventory(await nativeInvoke('studio_list_cameras'))}
function connectDroidcam(){return cameraAction(()=>nativeInvoke('studio_connect_droidcam',{wifiIp:$('cameraWifiIp').value,wifiPort:Number($('cameraWifiPort').value),mode:$('cameraMode').value,activate:true,usbDevice:$('cameraUsbDevice').value||null}))}
$('cameraConnectForm').onsubmit=e=>{e.preventDefault();connectDroidcam()};
$('cameraMode').onchange=()=>{$('cameraUsbWrap').hidden=$('cameraMode').value!=='usb'};
$('refreshCameras').onclick=()=>cameraAction(()=>nativeInvoke('studio_refresh_cameras'));
$('connectDroidcamQuick').onclick=()=>{openCameras();if(nativeInvoke)connectDroidcam()};
$('useC922Quick').onclick=()=>{openCameras();if(nativeInvoke)cameraAction(async()=>{const inventory=await nativeInvoke('studio_list_cameras');renderCameraInventory(inventory);const c=inventory.connected_cameras.find(c=>/c922/i.test(c.name));if(!c)throw Error('C922 Webcam was not detected. Check its USB connection and refresh devices.');return nativeInvoke('studio_select_camera',{deviceId:c.device_id,name:c.name})})};
const previousFeatureCommands=featureCommands;
featureCommands=()=>[{label:'Open Cameras and DroidCam',group:'Cameras',icon:'camera',run:openCameras},
 {label:'Connect DroidCam',group:'Cameras',icon:'camera',run:()=>{openCameras();connectDroidcam()}},
 {label:'Use C922 Webcam',group:'Cameras',icon:'camera',run:()=>$('useC922Quick').click()},...previousFeatureCommands()];

async function windowCommand(command){if(!nativeInvoke)return false;try{return await nativeInvoke('studio_window_'+command)}catch(error){toast('Window control unavailable: '+String(error));return false}}
async function syncMaximized(){if(!nativeInvoke)return;const maximized=await windowCommand('is_maximized');$('windowMaximize').setAttribute('aria-label',maximized?'Restore window':'Maximize window');$('windowMaximize').title=maximized?'Restore':'Maximize';$('maximizeIcon').setAttribute('d',maximized?'M5.5 3.5v-2h9v9h-2M3.5 5.5h9v9h-9z':'M3.5 3.5h9v9h-9z')}
$('windowMinimize').onclick=()=>windowCommand('minimize');
$('windowMaximize').onclick=async()=>{await windowCommand('toggle_maximize');await syncMaximized()};
$('windowClose').onclick=()=>windowCommand('close');
const titleSurface=e=>!e.target.closest('button,input,select,[data-tauri-drag-region="false"]');
$('titlebar').ondblclick=async e=>{if(titleSurface(e)){await windowCommand('toggle_maximize');await syncMaximized()}};
$('titlebar').onmousedown=e=>{if(nativeInvoke&&e.button===0&&titleSurface(e)){e.preventDefault();e.stopPropagation();if(e.detail===1)windowCommand('start_dragging')}};
window.addEventListener('resize',syncMaximized);syncMaximized();
